# Copies the pinned node.exe into src-tauri/binaries under the target-triple name Tauri's externalBin expects.
# Runs at build time only; the app never downloads node. Fails when the vendored file does not match the pin.
param([string]$Source = (Join-Path $PSScriptRoot '..\vendor\node\node.exe'))
$ErrorActionPreference = 'Stop'
# tauri build can start pwsh with a PSModulePath that does not autoload the core modules.
Import-Module Microsoft.PowerShell.Management, Microsoft.PowerShell.Utility -ErrorAction Stop
$pin = Get-Content -Raw (Join-Path $PSScriptRoot 'node-pin.json') | ConvertFrom-Json
if (-not (Test-Path $Source)) { throw "Pinned node.exe missing at $Source (expected $($pin.version))" }
# Hashed in .NET, not Get-FileHash, so the check does not depend on module autoload.
$sha = [System.Security.Cryptography.SHA256]::Create()
$stream = [System.IO.File]::OpenRead((Resolve-Path -LiteralPath $Source).Path)
try { $hash = ([System.BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '').ToLowerInvariant() }
finally { $stream.Dispose(); $sha.Dispose() }
if ($hash -ne $pin.sha256) { throw "node.exe sha256 $hash does not match pin $($pin.version) $($pin.sha256)" }
$dir = Join-Path $PSScriptRoot '..\src-tauri\binaries'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Copy-Item -LiteralPath $Source -Destination (Join-Path $dir 'node-x86_64-pc-windows-msvc.exe') -Force
Write-Output "staged node $($pin.version)"
# ffmpeg and ffprobe index and cut attached videos; they are pinned the same way and never fetched at runtime.
$ffpin = Get-Content -Raw (Join-Path $PSScriptRoot 'ffmpeg-pin.json') | ConvertFrom-Json
foreach ($tool in 'ffmpeg', 'ffprobe') {
  $src = Join-Path $PSScriptRoot "..\vendor\ffmpeg\$tool.exe"
  if (-not (Test-Path $src)) { throw "Pinned $tool.exe missing at $src (expected $($ffpin.version))" }
  $sha = [System.Security.Cryptography.SHA256]::Create()
  $stream = [System.IO.File]::OpenRead((Resolve-Path -LiteralPath $src).Path)
  try { $hash = ([System.BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '').ToLowerInvariant() }
  finally { $stream.Dispose(); $sha.Dispose() }
  if ($hash -ne $ffpin.$tool.sha256) { throw "$tool.exe sha256 $hash does not match pin $($ffpin.version) $($ffpin.$tool.sha256)" }
  Copy-Item -LiteralPath $src -Destination (Join-Path $dir "$tool-x86_64-pc-windows-msvc.exe") -Force
}
Write-Output "staged ffmpeg $($ffpin.version)"
# The draggy command line tool from core/ (cargo build --release -p draggy-cli), which the installer puts in bin\.
# Only a release needs the real one; other builds get an empty stand-in until it is built.
$cli = Join-Path $PSScriptRoot '..\..\core\target\release\draggy.exe'
$staged = Join-Path $dir 'draggy.exe'
if (Test-Path -LiteralPath $cli) {
  Copy-Item -LiteralPath $cli -Destination $staged -Force
  Write-Output 'staged draggy'
} elseif ($env:TAURI_ENV_DEBUG -eq 'false') {
  throw "draggy.exe missing at $cli; run cargo build --release -p draggy-cli in core"
} else {
  [System.IO.File]::WriteAllBytes($staged, [byte[]]@())
  Write-Output 'draggy.exe is not built; staged an empty stand-in'
}
