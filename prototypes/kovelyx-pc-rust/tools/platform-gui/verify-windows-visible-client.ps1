[CmdletBinding(DefaultParameterSetName='Probe')]
param(
  [Parameter(Mandatory=$true, ParameterSetName='Probe')][string]$Executable,
  [Parameter(Mandatory=$true, ParameterSetName='Probe')][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256,
  [Parameter(Mandatory=$true, ParameterSetName='SelfTest')][switch]$SelfTest
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# A pure predicate shared by generated synthetic tests and the actual Win32 probe.
function Test-VisibleClient($Observation, [int]$ExpectedPid) {
  return ($Observation.Handle -ne [IntPtr]::Zero -and
    $Observation.OwnerPid -eq $ExpectedPid -and $Observation.TopLevel -and
    $Observation.Visible -and !$Observation.Minimized -and $Observation.CloakKnown -and
    !$Observation.Cloaked -and $Observation.Width -gt 0 -and $Observation.Height -gt 0 -and
    $Observation.HasTitle)
}
if ($SelfTest) {
  $prototype = @{ Handle = [IntPtr]1; OwnerPid=17; TopLevel=$true; Visible=$true;
    Minimized=$false; CloakKnown=$true; Cloaked=$false; Width=720; Height=576; HasTitle=$true }
  if (!(Test-VisibleClient $prototype 17)) { throw 'Synthetic positive case failed.' }
  foreach ($change in @(@{Handle=[IntPtr]::Zero}, @{OwnerPid=18}, @{TopLevel=$false},
      @{Visible=$false}, @{Minimized=$true}, @{CloakKnown=$false}, @{Cloaked=$true},
      @{Width=0}, @{Height=0}, @{HasTitle=$false})) {
    $state = $prototype.Clone()
    foreach ($key in $change.Keys) { $state[$key] = $change[$key] }
    if (Test-VisibleClient $state 17) { throw 'Synthetic invalid window accepted.' }
  }
  Write-Host '11/11 synthetic window-predicate cases passed (not Win32 runtime).'
  return
}

# This deliberately refuses service/session-zero or non-disposable computers.
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne 'anderson76389/Kovelyx' -or
    [Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
  throw 'Requires dedicated disposable GitHub-hosted Windows runner.'
}
$session = (Get-Process -Id $PID).SessionId
if ($session -eq 0 -or ![Environment]::UserInteractive) {
  throw 'Runner has no interactive desktop. No GUI claim.'
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (![Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw 'Cannot install exact application firewall block. No launch.'
}
# Disallow redirected paths and probe only the known app-specific directories.
function Assert-RealPath([string]$Path) {
  $item = Get-Item -LiteralPath $Path -Force
  while ($null -ne $item) {
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Reparse path refused.' }
    if ($item -is [IO.FileInfo]) { $item=$item.Directory } else { $item=$item.Parent }
  }
}
$bin = Get-Item -LiteralPath $Executable -Force
if ($bin.PSIsContainer -or $bin.Name -ine 'Kovelyx-Essai.exe' -or $bin.FullName -notmatch '^[A-Za-z]:\\') {
  throw 'Expected exact local native executable.'
}
Assert-RealPath $bin.FullName
$runnerRoot = (Get-Item -LiteralPath $env:RUNNER_TEMP).FullName.TrimEnd('\') + '\'
if (!$bin.FullName.StartsWith($runnerRoot, [StringComparison]::OrdinalIgnoreCase)) {
  throw 'Stage verified binary in a unique RUNNER_TEMP directory first.'
}
if ((Get-FileHash -LiteralPath $bin.FullName -Algorithm SHA256).Hash -ine $ExpectedSha256) {
  throw 'Linked artifact hash mismatch; refusing launch.'
}
$profile = [Environment]::GetFolderPath('UserProfile')
$roaming = [Environment]::GetFolderPath('ApplicationData')
$local = [Environment]::GetFolderPath('LocalApplicationData')
if (!$profile -or $roaming -ne (Join-Path $profile 'AppData\Roaming') -or
    $local -ne (Join-Path $profile 'AppData\Local') -or
    $roaming -ne $env:APPDATA -or $local -ne $env:LOCALAPPDATA) {
  throw 'Unexpected known folders; no profile initialization.'
}
foreach ($path in @($profile,$roaming,$local)) { Assert-RealPath $path }
foreach ($path in @($roaming,$local)) {
  foreach ($name in @('Kovelyx-Essai','Nuvio','nuvio-gpui','Nuvio GPUI')) {
    if (Test-Path -LiteralPath (Join-Path $path $name)) { throw 'Existing app-specific data in runner profile.' }
  }
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class NuvioWindowProbe {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out Rect bounds);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextLength(IntPtr h);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, uint attribute, out uint value, uint size);
}
'@
function Get-Observation([Diagnostics.Process]$Process) {
  $Process.Refresh()
  $h = $Process.MainWindowHandle
  if ($h -eq [IntPtr]::Zero) { return $null }
  [uint32]$owner = 0; [uint32]$cloak = 0
  $rect = [NuvioWindowProbe+Rect]::new()
  $thread = [NuvioWindowProbe]::GetWindowThreadProcessId($h, [ref]$owner)
  if (!$thread -or ![NuvioWindowProbe]::GetClientRect($h, [ref]$rect)) { return $null }
  $result = [NuvioWindowProbe]::DwmGetWindowAttribute($h,14,[ref]$cloak,4)
  return @{ Handle=$h; OwnerPid=$owner; Width=$rect.Right-$rect.Left; Height=$rect.Bottom-$rect.Top;
    TopLevel=([NuvioWindowProbe]::GetAncestor($h,2) -eq $h); Visible=[NuvioWindowProbe]::IsWindowVisible($h);
    Minimized=[NuvioWindowProbe]::IsIconic($h); CloakKnown=($result -eq 0); Cloaked=($cloak -ne 0);
    HasTitle=([NuvioWindowProbe]::GetWindowTextLength($h) -gt 0) }
}

# Refuse to alter policy or disable safeguards. A local block must be effective in
# every active profile. An existing broad allow cannot override an explicit block.
$profiles = @(Get-NetFirewallProfile -PolicyStore ActiveStore)
if ($profiles.Count -ne 3 -or @($profiles | Where-Object { $_.Enabled -ne 'True' -or $_.AllowLocalFirewallRules -eq 'False' }).Count) {
  throw 'Firewall disabled or prohibits local rules; no launch.'
}
$ruleId = 'Nuvio-GPUI-disposable-probe-' + [Guid]::NewGuid().ToString('N')
if (Get-NetFirewallRule -Name $ruleId -PolicyStore PersistentStore -ErrorAction SilentlyContinue) { throw 'Rule collision.' }
$created = $false; $child = $null
try {
  # The rule is scoped only to this exact verified binary. No other policy changes.
  $null = New-NetFirewallRule -Name $ruleId -DisplayName $ruleId -PolicyStore PersistentStore -Direction Outbound -Action Block -Enabled True -Profile Any -Program $bin.FullName
  $created = $true
  $active = @(Get-NetFirewallRule -Name $ruleId -PolicyStore ActiveStore)
  if ($active.Count -ne 1 -or $active[0].Enabled -ne 'True' -or $active[0].Direction -ne 'Outbound' -or $active[0].Action -ne 'Block' -or $active[0].Profile -ne 'Any') { throw 'Exact outbound rule not active.' }
  $filter = Get-NetFirewallApplicationFilter -AssociatedNetFirewallRule $active[0]
  if ($filter.Program -ine $bin.FullName) { throw 'Rule program mismatch.' }
  # Start the verified executable directly, with no inherited CI access variables,
  # no shell, no arguments and no hidden-window or headless switch. The new
  # process keeps the real interactive Windows desktop/session and known folders.
  $windows = [Environment]::GetFolderPath('Windows')
  if (!$windows -or $windows -notmatch '^[A-Za-z]:\\') { throw 'Unexpected Windows directory.' }
  Assert-RealPath $windows
  $system32 = Join-Path $windows 'System32'
  Assert-RealPath $system32
  $tempPath = Join-Path $runnerRoot ('nuvio-probe-tmp-' + [Guid]::NewGuid().ToString('N'))
  $null = New-Item -ItemType Directory -Path $tempPath
  Assert-RealPath $tempPath
  $startInfo = [Diagnostics.ProcessStartInfo]::new()
  $startInfo.FileName = $bin.FullName
  $startInfo.WorkingDirectory = $bin.DirectoryName
  $startInfo.UseShellExecute = $false
  $startInfo.Environment.Clear()
  $environment = @{
    SystemRoot=$windows; WINDIR=$windows; SystemDrive=([IO.Path]::GetPathRoot($windows).TrimEnd('\'));
    PATH=($system32 + ';' + $windows); USERPROFILE=$profile; APPDATA=$roaming;
    LOCALAPPDATA=$local; TEMP=$tempPath; TMP=$tempPath; LANG='en_US.UTF-8'
  }
  foreach ($key in $environment.Keys) { $startInfo.Environment[$key] = $environment[$key] }
  # Drain both application streams to the null stream; never display, save,
  # forward or upload runtime log bytes. This also avoids pipe-buffer stalls.
  $startInfo.RedirectStandardOutput = $true
  $startInfo.RedirectStandardError = $true
  if ((Get-FileHash -LiteralPath $bin.FullName -Algorithm SHA256).Hash -ine $ExpectedSha256) {
    throw 'Artifact changed before process launch.'
  }
  $child = [Diagnostics.Process]::Start($startInfo)
  if ($null -eq $child) { throw 'Verified app launch did not return a process.' }
  $stdoutDrain = $child.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
  $stderrDrain = $child.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
  if ($child.SessionId -ne $session -or $child.MainModule.FileName -ine $bin.FullName) {
    throw 'Unexpected child session or executable identity.'
  }
  $clock = [Diagnostics.Stopwatch]::StartNew(); $stable = 0; $lastHandle=[IntPtr]::Zero
  while ($clock.Elapsed.TotalSeconds -lt 30) {
    if ($child.HasExited) { throw 'Application exited before a positively identified visible client.' }
    $obs=Get-Observation $child
    if ($null -ne $obs -and (Test-VisibleClient $obs $child.Id)) {
      if ($lastHandle -eq $obs.Handle) { $stable++ } else { $lastHandle=$obs.Handle; $stable=1 }
      if ($stable -ge 5) { break }
    } else { $stable=0; $lastHandle=[IntPtr]::Zero }
    Start-Sleep -Milliseconds 500
  }
  if ($stable -lt 5) { throw 'No stable, visible, titled nonzero client in interactive session (possible runner/GPU limitation).' }
  $obs=Get-Observation $child
  if ($null -eq $obs -or !(Test-VisibleClient $obs $child.Id) -or $obs.Handle -ne $lastHandle) { throw 'Client identity/visibility changed before close.' }
  Write-Host ('Visible Win32 client confirmed: {0}x{1}; process-owned and stable; no rendered-pixel or route claim.' -f $obs.Width,$obs.Height)
  if (!$child.CloseMainWindow()) { throw 'WM_CLOSE request was not accepted.' }
  if (!$child.WaitForExit(20000)) { throw 'Application did not close gracefully.' }
  if ($child.ExitCode -ne 0) { throw ('Application close exit code: {0}' -f $child.ExitCode) }
  if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($stdoutDrain,$stderrDrain),5000)) { throw 'Application output streams did not close.' }
  Write-Host 'No-argument launch and graceful native window close passed.'
} finally {
  try {
    if ($null -ne $child) {
      if (!$child.HasExited) { $child.Kill(); if (!$child.WaitForExit(10000)) { throw 'Failed to terminate own probe process.' } }
      $child.Dispose()
    }
  } finally {
    if ($created) {
      # Remove only the unique rule created by this invocation, and check removal.
      Remove-NetFirewallRule -Name $ruleId -PolicyStore PersistentStore
      if (Get-NetFirewallRule -Name $ruleId -PolicyStore PersistentStore -ErrorAction SilentlyContinue) { throw 'Own rule cleanup failed.' }
    }
  }
}
