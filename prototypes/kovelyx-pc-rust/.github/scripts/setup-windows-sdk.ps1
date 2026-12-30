$ErrorActionPreference = 'Stop'
$sdk = (Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots').KitsRoot10
$kit = Get-ChildItem (Join-Path $sdk 'bin') -Directory | Where-Object { $_.Name -match '^\d+(\.\d+){3}$' -and (Test-Path (Join-Path $_.FullName 'x64\fxc.exe')) -and (Test-Path (Join-Path $_.FullName 'x64\rc.exe')) } | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (!$kit -or $env:GPUI_SHADERS_DIR) { throw 'Installed Windows SDK and no shader override required' }
$dir = Join-Path $kit.FullName 'x64'
$include=Join-Path $sdk ('Include\'+$kit.Name)
$lib=Join-Path $sdk ('Lib\'+$kit.Name)
foreach ($component in @((Join-Path $dir 'fxc.exe'),(Join-Path $dir 'rc.exe'),(Join-Path $dir 'mt.exe'),(Join-Path $dir 'midl.exe'),(Join-Path $include 'um\Windows.h'),(Join-Path $include 'shared\windef.h'),(Join-Path $lib 'um\x64\d3d11.lib'),(Join-Path $lib 'um\x64\dxgi.lib'),(Join-Path $lib 'um\x64\user32.lib'),(Join-Path $lib 'ucrt\x64\ucrt.lib'))) {
  if (!(Test-Path -LiteralPath $component -PathType Leaf)) { throw 'Required native SDK component is unavailable' }
  Write-Host ('SDK component: '+[IO.Path]::GetFileName($component))
}
"GPUI_FXC_PATH=$(Join-Path $dir 'fxc.exe')" | Out-File $env:GITHUB_ENV -Encoding utf8 -Append
$dir | Out-File $env:GITHUB_PATH -Encoding utf8 -Append
