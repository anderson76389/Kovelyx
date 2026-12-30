<#
Installs a package of Kovelyx-Essai into a new folder, checks it, installs it again and removes it.

It writes to the registry and the Start menu of the current user, as any installation does, and takes that
back. It never starts the app itself: only `--help`, which opens no window and no data folder.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [Parameter(Mandatory = $true)][string]$Folder,
    # Leaves the last installation in place, to try it by hand.
    [switch]$Keep
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.anderson76389.KovelyxEssai'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Kovelyx-Essai.lnk'
$exe = Join-Path $Folder 'Kovelyx-Essai.exe'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
if ($Folder -notmatch '^[A-Za-z]:\\' -or $Folder -match '["/]') { throw 'Expected an absolute local folder.' }
foreach ($place in @($key, $link, $Folder)) {
    if (Test-Path -LiteralPath $place) { throw "Something is installed already: $place" }
}
function Install([string]$To, [int]$Code, [string]$What) {
    # NSIS takes the rest of the line as the folder: it is last, and without quotes.
    $run = Start-Process -FilePath $Installer -ArgumentList "/S /D=$To" -PassThru -Wait
    if ($run.ExitCode -ne $Code) { throw "$What`: exit code $($run.ExitCode) instead of $Code" }
    Write-Host "$What`: as expected"
}
function Assert([bool]$Is, [string]$What) { if (!$Is) { throw "Not so: $What" } }

Install $Folder 0 'A new installation'
$files = @('Kovelyx-Essai.exe', 'libmpv-2.dll', 'LICENSE.txt', 'RuntimeNotices.txt', 'icon.ico', 'Uninstall.exe',
    'binaries\nuvio_engine.dll', 'binaries\nuvio-usenet.exe', 'audiosync-runtime\sherpa-onnx-c-api.dll',
    'audiosync-runtime\onnxruntime.dll', 'licenses\audio_sync_NOTICE.md')
foreach ($file in $files) { Assert (Test-Path -LiteralPath (Join-Path $Folder $file) -PathType Leaf) "$file is installed" }
$entry = Get-ItemProperty -LiteralPath $key
Assert ($entry.DisplayName -ceq 'Kovelyx-Essai') 'Windows displays Kovelyx-Essai'
Assert ($entry.InstallLocation -eq $Folder) 'Windows knows the folder'
Assert (Test-Path -LiteralPath $link) 'the Start menu has it'
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath
Assert ($target -eq $exe) 'the Start menu leads to it'

# Only Windows itself on the path: what else it needs has to be in the package.
$path = $env:PATH
try {
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $help = Start-Process -FilePath $exe -ArgumentList '--help' -PassThru -WindowStyle Hidden
    if (!$help.WaitForExit(20000)) { $help.Kill(); throw 'The program did not answer.' }
    Assert ($help.ExitCode -eq 0) 'the program answers'
} finally { $env:PATH = $path }

$own = Join-Path $Folder 'not-ours.txt'
Set-Content -LiteralPath $own -Value 'stays'
# A program that runs is open for reading only.
$running = [IO.File]::Open($exe, 'Open', 'Read', 'Read')
try { Install $Folder 3 'An update while the program runs' } finally { $running.Dispose() }
Assert (Test-Path -LiteralPath (Join-Path $Folder 'libmpv-2.dll')) 'the refused update changed nothing'
$before = (Get-Item -LiteralPath $exe).CreationTimeUtc
Install $Folder 0 'An update'
Assert (Test-Path -LiteralPath $own) 'the update leaves other files alone'
Assert ((Get-Item -LiteralPath $exe).Length -gt 0 -and (Test-Path -LiteralPath $key)) 'the update is installed'

$other = "$Folder-other"
$null = New-Item -ItemType Directory -Path $other
Set-Content -LiteralPath (Join-Path $other 'something.txt') -Value 'stays'
Install $other 2 'A folder with something else in it'
Assert (@(Get-ChildItem -LiteralPath $other).Count -eq 1) 'that folder is as it was'
Remove-Item -LiteralPath (Join-Path $other 'something.txt')
Remove-Item -LiteralPath $other

if ($Keep) { Write-Host "Left in $Folder"; return }
$null = Start-Process -FilePath (Join-Path $Folder 'Uninstall.exe') -ArgumentList '/S' -PassThru -Wait
# It goes on from a copy, so that it can remove itself.
$until = (Get-Date).AddSeconds(60)
while ((Test-Path -LiteralPath (Join-Path $Folder 'Uninstall.exe')) -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 300 }
Start-Sleep -Milliseconds 700
Assert (!(Test-Path -LiteralPath $key)) 'Windows has forgotten it'
Assert (!(Test-Path -LiteralPath $link)) 'the Start menu has not got it any more'
$left = @(Get-ChildItem -LiteralPath $Folder -Recurse -Force | ForEach-Object { $_.Name })
Assert ($left.Count -eq 1 -and $left[0] -eq 'not-ours.txt') "only the other file is left, not $($left -join ', ')"
Remove-Item -LiteralPath $own
Remove-Item -LiteralPath $Folder
Write-Host 'Removed without a trace'
