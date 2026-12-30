[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$ProductionMain,
      [string]$ProductionExecutable,
      [string]$ExpectedExecutableSha256,
      [string]$OriginalExecutable)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if ($env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_REPOSITORY -cne 'haaihond/NuvioDesktop-rs') { throw 'Use an isolated Windows runner in the dedicated repository.' }
function Get-Subsystem([string]$File) {
  $stream=[IO.File]::OpenRead($File)
  $reader=[IO.BinaryReader]::new($stream)
  try {
    if ($stream.Length -lt 256 -or $reader.ReadUInt16() -ne 0x5a4d) { throw 'Not an MZ executable.' }
    $stream.Position=0x3c; $offset=[long]$reader.ReadUInt32()
    if ($offset -lt 64 -or $offset+24+70 -gt $stream.Length) { throw 'Invalid PE offset.' }
    $stream.Position=$offset
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Not x64 PE.' }
    $stream.Position=$offset+20; $optSize=$reader.ReadUInt16()
    if ($optSize -lt 70 -or $offset+24+$optSize -gt $stream.Length) { throw 'Invalid PE optional header.' }
    $stream.Position=$offset+24
    if ($reader.ReadUInt16() -ne 0x20b) { throw 'Not PE32+.' }
    $stream.Position=$offset+24+68
    return $reader.ReadUInt16()
  } finally { $reader.Dispose() }
}
function Test-Cli([string]$File,[string]$Arg,[int]$Exit,[string]$ExpectedText,[bool]$Stdout) {
  $start=[Diagnostics.ProcessStartInfo]::new()
  $start.FileName=$File; $start.WorkingDirectory=(Split-Path -Parent $File)
  $start.UseShellExecute=$false; $start.RedirectStandardOutput=$true; $start.RedirectStandardError=$true
  $start.StandardOutputEncoding=[Text.Encoding]::UTF8; $start.StandardErrorEncoding=[Text.Encoding]::UTF8
  $start.ArgumentList.Add($Arg)
  $start.Environment.Clear()
  foreach ($name in @('SystemRoot','WINDIR','SystemDrive','TEMP','TMP','USERPROFILE','APPDATA','LOCALAPPDATA')) {
    $value=[Environment]::GetEnvironmentVariable($name)
    if ($value) { $start.Environment[$name]=$value }
  }
  $start.Environment['PATH']=(Join-Path $env:SystemRoot 'System32')+';'+$env:SystemRoot
  $child=[Diagnostics.Process]::Start($start)
  try {
    $outTask=$child.StandardOutput.ReadToEndAsync(); $errTask=$child.StandardError.ReadToEndAsync()
    if (!$child.WaitForExit(15000)) { throw 'CLI probe timed out.' }
    if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($outTask,$errTask),5000)) { throw 'CLI output timed out.' }
    $out=$outTask.Result; $err=$errTask.Result
    if ($child.ExitCode -ne $Exit) { throw 'CLI exit status mismatch.' }
    if ($Stdout) {
      if (!$out.Contains($ExpectedText) -or $err.Length -ne 0) { throw 'CLI stdout mismatch.' }
    } else {
      if (!$err.Contains($ExpectedText) -or $out.Length -ne 0) { throw 'CLI stderr mismatch.' }
    }
  } finally {
    if (!$child.HasExited) { $child.Kill(); $null=$child.WaitForExit(1000) }
    $child.Dispose()
  }
}
if ($OriginalExecutable) {
  $original=(Resolve-Path -LiteralPath $OriginalExecutable).Path
  if ((Get-FileHash -LiteralPath $original -Algorithm SHA256).Hash -ine 'c6ad33e9d54ef4be633c5fd8d5a181816ad5fad873bb7b67bec420eaf6ee01c0' -or (Get-Subsystem $original) -ne 3) { throw 'Original f1ef binary identity or console subsystem mismatch.' }
  Write-Host 'Original f1ef Windows x64 artifact: exact SHA confirmed, PE subsystem 3 (console).'
}
# Test release attribute + *exact* production output arms and console helper in an
# isolated no-dependency Rust executable. Only the parser is a synthetic stub,
# and normal GUI continuation is replaced by a no-op; this is not a GUI test.
$src=[IO.File]::ReadAllText((Resolve-Path -LiteralPath $ProductionMain))
$attribute=[regex]::Match($src,'(?s)#!\[cfg_attr\(\s*all\(target_os = "windows", not\(debug_assertions\), not\(test\)\),\s*windows_subsystem = "windows"\s*\)\]')
$early=[regex]::Match($src,'(?s)fn main\(\) -> std::process::ExitCode \{.*?(?=    #\[cfg\(target_os = "linux"\)\])')
$helper=[regex]::Match($src,'(?s)#\[cfg\(all\(target_os = "windows", not\(debug_assertions\), not\(test\)\)\)\]\s*mod cli_console \{.*?(?=\r?\n#\[derive\(Default\)\]\s*struct StartupStatus)')
if (!$attribute.Success -or !$early.Success -or !$helper.Success -or $helper.Value.Contains('AllocConsole')) { throw 'Production source extraction mismatch.' }
$stub=@'
mod launch {
    pub enum Launch { Help, Other }
    pub fn parse(mut args: impl Iterator<Item=std::ffi::OsString>) -> Result<Launch, &'static str> {
        match args.next() {
            Some(arg) if arg == "--help" => Ok(Launch::Help),
            Some(arg) if arg == "--unsupported-smoke-option" => Err("Unsupported Nuvio route or option."),
            _ => Ok(Launch::Other),
        }
    }
}
'@
$fixture=$stub+"`n"+$helper.Value+"`n"+$early.Value+"    let _ = launch; std::process::ExitCode::SUCCESS`n}`n"
$root=Join-Path $env:RUNNER_TEMP ('nuvio-subsystem-'+[Guid]::NewGuid().ToString('N'))
$null=New-Item -ItemType Directory -Path $root
foreach ($name in @('baseline','fixed')) {
  $file=Join-Path $root ($name+'.rs'); $exe=Join-Path $root ($name+'.exe')
  $body=if ($name -eq 'fixed') { $attribute.Value+"`n"+$fixture } else { $fixture }
  [IO.File]::WriteAllText($file,$body,[Text.UTF8Encoding]::new($false))
  rustc --edition 2024 --target x86_64-pc-windows-msvc -C opt-level=2 -C debug-assertions=no $file -o $exe
  if ($LASTEXITCODE -ne 0) { throw 'Isolated native MSVC fixture link failed.' }
  $expected=if ($name -eq 'fixed') { 2 } else { 3 }
  $actual=Get-Subsystem $exe
  if ($actual -ne $expected) { throw 'PE subsystem mismatch.' }
  Test-Cli $exe '--help' 0 'nuvio-rs [FILE | HTTP(S) URL]' $true
  Test-Cli $exe '--unsupported-smoke-option' 2 'Unsupported Nuvio route or option.' $false
  Write-Host ('Isolated Rust fixture {0}: PE subsystem={1}; redirected help/0 and invalid-option stderr/2 pass.' -f $name,$actual)
}
if ($ProductionExecutable) {
  if (!$ExpectedExecutableSha256 -or $ExpectedExecutableSha256 -notmatch '^[0-9a-fA-F]{64}$') { throw 'Trusted production executable digest required.' }
  $exe=(Resolve-Path -LiteralPath $ProductionExecutable).Path
  if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ine $ExpectedExecutableSha256) { throw 'Production executable digest mismatch.' }
  if ((Get-Subsystem $exe) -ne 2) { throw 'Production executable is not GUI subsystem.' }
  Test-Cli $exe '--help' 0 'nuvio-rs [FILE | HTTP(S) URL]' $true
  Test-Cli $exe '--unsupported-smoke-option' 2 'Unsupported Nuvio route or option.' $false
  Write-Host 'Production x64 PE subsystem=2; redirected help/0 and invalid-option stderr/2 pass. GUI runtime not tested by this probe.'
}
