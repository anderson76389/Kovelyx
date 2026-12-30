# Dot-source into the existing authorized Windows Auth smoke, which must already
# validate a live app process, hash, isolated profile/network and actual HWND.
# Call only after fixed positive UIA names cannot be established; a mismatch is
# never accepted as success and no click or account operation is performed.
function Invoke-VerifiedAuthOcr {
  param([Parameter(Mandatory=$true)][Diagnostics.Process]$App,
        [Parameter(Mandatory=$true)][IntPtr]$ExactHwnd,
        [Parameter(Mandatory=$true)][string]$OcrDll,
        [Parameter(Mandatory=$true)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256)
  if ($env:GITHUB_REPOSITORY -cne 'haaihond/NuvioDesktop-rs' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') { throw 'Requires disposable hosted Windows account verification runner.' }
  $App.Refresh()
  if ($App.HasExited -or $ExactHwnd -eq [IntPtr]::Zero -or $App.MainWindowHandle -ne $ExactHwnd) { throw 'Auth OCR target is not the verified live client.' }
  $item=Get-Item -LiteralPath $OcrDll -Force
  $base=(Get-Item -LiteralPath $env:RUNNER_TEMP).FullName.TrimEnd('\')+'\'
  if ($item.PSIsContainer -or $item.Name -cne 'auth-client-ocr.dll' -or !$item.FullName.StartsWith($base,[StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected OCR helper path.' }
  $cursor=$item
  while ($null -ne $cursor) {
    if ($cursor.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'OCR helper path redirected.' }
    if ($cursor -is [IO.FileInfo]) { $cursor=$cursor.Directory } else { $cursor=$cursor.Parent }
  }
  if ((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash -ine $ExpectedSha256) { throw 'OCR helper digest mismatch.' }
  if (-not ('NuvioAuthOcrDelegate' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[UnmanagedFunctionPointer(CallingConvention.Winapi)]
public delegate int NuvioAuthOcrDelegate(IntPtr hwnd, uint pid);
'@
  }
  # Load only the exact newly compiled, digest-verified DLL, no search by name.
  $module=[Runtime.InteropServices.NativeLibrary]::Load($item.FullName)
  try {
    $entry=[Runtime.InteropServices.NativeLibrary]::GetExport($module,'VerifyAuthClient')
    $call=[Runtime.InteropServices.Marshal]::GetDelegateForFunctionPointer($entry,[type]'NuvioAuthOcrDelegate')
    $code=$call.Invoke($ExactHwnd,[uint32]$App.Id)
  } finally { [Runtime.InteropServices.NativeLibrary]::Free($module) }
  $App.Refresh()
  if ($App.HasExited -or $App.MainWindowHandle -ne $ExactHwnd) { throw 'Auth window identity changed.' }
  switch ($code) {
    0 { Write-Host 'Auth OCR: Welcome Back, Email, Password, exact Sign In uniquely observed in order in owned client.'; return $true }
    10 { Write-Host 'Auth OCR unverified: target identity, foreground, visibility, or size changed.' }
    11 { Write-Host 'Auth OCR unverified: client dimensions outside bound.' }
    12 { Write-Host 'Auth OCR unverified: installed English OCR unavailable or bitmap exceeds supported size.' }
    13 { Write-Host 'Auth OCR unverified: client-only rendering failed.' }
    14 { Write-Host 'Auth OCR unverified: invalid text geometry.' }
    15 { Write-Host 'Auth OCR unverified: duplicate fixed label.' }
    16 { Write-Host 'Auth OCR unverified: missing fixed label.' }
    17 { Write-Host 'Auth OCR unverified: labels not in required vertical order.' }
    18 { Write-Host 'Auth OCR unverified: potential split Sign In with Link.' }
    default { Write-Host 'Auth OCR unverified: Windows OCR/runtime failure.' }
  }
  return $false
}
