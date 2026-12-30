[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Executable,
      [Parameter(Mandatory=$true)][string]$TestAccount,
      [switch]$DisposableOffline)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Windows is required.' }
if (!$DisposableOffline -or $TestAccount -cnotmatch '^nuvio-smoke-[a-z0-9]{1,6}$') { throw 'Use an explicitly confirmed offline disposable local account.' }
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$local = Get-LocalUser -Name $TestAccount
if (!$local.Enabled -or $local.SID.Value -ne $id.User.Value -or $env:SESSIONNAME -ne 'Console' -or
    ([Security.Principal.WindowsPrincipal]::new($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Use the matching unelevated local console account.'
}
function RealDir([string]$Path) {
    if ($Path -notmatch '^[A-Za-z]:\\') { throw 'Expected absolute local directory.' }
    $dir = Get-Item -LiteralPath $Path -Force
    if (!$dir.PSIsContainer) { throw 'Expected an existing directory.' }
    while ($null -ne $dir) {
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected path.' }
        $dir = $dir.Parent
    }
}
function Offline {
    $rows = @(Get-NetIPAddress)
    if (!$rows.Count) { throw 'Cannot verify offline state.' }
    foreach ($row in $rows) {
        $ip = [Net.IPAddress]::Parse($row.IPAddress)
        if (![Net.IPAddress]::IsLoopback($ip) -and !$ip.Equals([Net.IPAddress]::Any) -and !$ip.Equals([Net.IPAddress]::IPv6Any)) {
            throw 'Disconnect non-loopback networking first.'
        }
    }
}
$homeDir = [Environment]::GetFolderPath('UserProfile')
$data = [Environment]::GetFolderPath('ApplicationData')
$cache = [Environment]::GetFolderPath('LocalApplicationData')
$registered = (Get-ItemProperty -LiteralPath ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\' + $id.User.Value)).ProfileImagePath
if ($homeDir -ne [Environment]::ExpandEnvironmentVariables($registered) -or $homeDir -ne $env:USERPROFILE -or
    $data -ne (Join-Path $homeDir 'AppData\Roaming') -or $cache -ne (Join-Path $homeDir 'AppData\Local') -or
    $data -ne $env:APPDATA -or $cache -ne $env:LOCALAPPDATA) { throw 'Unexpected known folders.' }
foreach ($path in @($homeDir,$data,$cache)) { RealDir $path }
function Fresh {
    foreach ($path in @($data,$cache)) {
        if (@(Get-ChildItem -LiteralPath $path -Force | Where-Object { $_.Name -in @('Kovelyx-Essai','Nuvio') }).Count) {
            throw 'Existing Nuvio data; revert the disposable snapshot.'
        }
    }
}
Fresh
Offline
if ($Executable -notmatch '^[A-Za-z]:\\') { throw 'Expected absolute local executable path.' }
$bin = Get-Item -LiteralPath $Executable -Force
if ($bin.PSIsContainer -or $bin.Name -notin @('Kovelyx-Essai.exe','nuvio-gpui.exe') -or ($bin.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected a trusted Kovelyx-Essai.exe or developer build.'
}
RealDir $bin.DirectoryName
$evidence = Join-Path $homeDir ('nuvio-gpui-smoke.' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $evidence
Write-Host "Local evidence: $evidence"
$script:child = $null
function Launch([string]$Label,[string]$Option='') {
    $opts = @{FilePath=$bin.FullName;WorkingDirectory=$bin.DirectoryName;PassThru=$true
        RedirectStandardOutput=(Join-Path $evidence "$Label.stdout")
        RedirectStandardError=(Join-Path $evidence "$Label.stderr")}
    if ($Option) { $opts.ArgumentList = @($Option) }
    $script:child = Start-Process @opts
}
function Cleanup {
    if ($null -eq $script:child) { return }
    try {
        if (!$script:child.HasExited) {
            if ($script:child.CloseMainWindow()) { $null = $script:child.WaitForExit(2000) }
            if (!$script:child.HasExited) { $script:child.Kill() }
            if (!$script:child.WaitForExit(3000)) { throw 'Owned child did not exit.' }
        }
    } finally { $script:child.Dispose(); $script:child=$null }
}
function Probe([string]$Label,[string]$Option,[int]$Code) {
    Launch $Label $Option
    if (!$script:child.WaitForExit(8000) -or $script:child.ExitCode -ne $Code) { throw "Failed $Label probe." }
    Cleanup
}
$overrides = @{}
try {
    foreach ($name in @('NUVIO_LIBMPV_PATH','NUVIO_GPUI_DIAGNOSTICS','NUVIO_USENET_ENGINE','NUVIO_TORRENT_ENGINE')) {
        $overrides[$name] = [Environment]::GetEnvironmentVariable($name,'Process')
        [Environment]::SetEnvironmentVariable($name,$null,'Process')
    }
    Probe 'help' '--help' 0
    $help = Get-Content -LiteralPath (Join-Path $evidence 'help.stdout') -Raw
    if ($help -notmatch '(?m)^kovelyx-essai ' -or $help -notmatch '--open-uri') { throw 'Unexpected help output.' }
    Probe 'invalid-option' '--unsupported-smoke-option' 2
    Fresh
    Offline
    Launch 'startup'
    for ($i=0; $i -lt 12; $i++) {
        if ($script:child.WaitForExit(1000)) { throw "Startup stopped early: $($script:child.ExitCode)." }
        Offline
    }
    if (Select-String -LiteralPath (Join-Path $evidence 'startup.stderr') -Pattern 'Could not open Nuvio|panicked at|fatal runtime error' -Quiet) { throw 'Fatal startup error.' }
    $storage = Join-Path $data 'Kovelyx-Essai'
    RealDir $storage
    $sqlite = $false
    foreach ($name in @('nuvio.db','account.db')) {
        $path = Join-Path $storage $name
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { continue }
        if ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked database.' }
        $file = [IO.File]::Open($path,'Open','Read','ReadWrite')
        try {
            $bytes = [byte[]]::new(16)
            if ($file.Read($bytes,0,16) -eq 16 -and [Text.Encoding]::ASCII.GetString($bytes) -ceq ('SQLite format 3'+[char]0)) { $sqlite=$true }
        } finally { $file.Dispose() }
    }
    if (!$sqlite -or $script:child.HasExited) { throw 'No fresh SQLite store or process exited.' }
    Cleanup
    @("sha256=$((Get-FileHash -LiteralPath $bin.FullName).Hash)","windows_version=$([Environment]::OSVersion.Version)","architecture=$env:PROCESSOR_ARCHITECTURE",
      'help=passed','invalid_option=passed','process_startup=passed','fresh_sqlite=passed','visual_window=not_tested','decoded_frame=not_tested','hardware_decode=not_tested','installer_state=not_tested') |
        Set-Content -LiteralPath (Join-Path $evidence 'result.txt')
} finally {
    try { Cleanup } finally {
        foreach ($name in $overrides.Keys) { [Environment]::SetEnvironmentVariable($name,$overrides[$name],'Process') }
    }
}
