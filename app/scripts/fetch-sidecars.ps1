# Fetches the pinned node.exe (with npm), ffmpeg.exe, and ffprobe.exe for Windows into vendor/ and checks every SHA-256.
$ErrorActionPreference = 'Stop'
# The progress bar slows Invoke-WebRequest and Expand-Archive many times over in Windows PowerShell 5.1.
$ProgressPreference = 'SilentlyContinue'
Import-Module Microsoft.PowerShell.Management, Microsoft.PowerShell.Utility, Microsoft.PowerShell.Archive -ErrorAction Stop

$here = $PSScriptRoot
$vendor = Join-Path $here '..\vendor'
$nodeDir = Join-Path $vendor 'node'
$ffmpegDir = Join-Path $vendor 'ffmpeg'
New-Item -ItemType Directory -Force -Path $nodeDir, $ffmpegDir | Out-Null

$work = Join-Path ([System.IO.Path]::GetTempPath()) ("draggy-sidecars-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null

function Get-FileSha256([string]$Path) {
  $sha = [System.Security.Cryptography.SHA256]::Create()
  $stream = [System.IO.File]::OpenRead((Resolve-Path -LiteralPath $Path).Path)
  try { return ([System.BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '').ToLowerInvariant() }
  finally { $stream.Dispose(); $sha.Dispose() }
}

function Assert-Sha256([string]$Path, [string]$Expected) {
  $got = Get-FileSha256 $Path
  if ($got -ne $Expected) { throw "$Path sha256 $got does not match pin $Expected" }
}

try {
  $nodePin = Get-Content -Raw (Join-Path $here 'node-pin.json') | ConvertFrom-Json
  $nodeVer = $nodePin.version
  $nodeZipName = "node-$nodeVer-win-x64.zip"
  $nodeZip = Join-Path $work $nodeZipName
  Invoke-WebRequest -Uri "https://nodejs.org/dist/$nodeVer/$nodeZipName" -OutFile $nodeZip -UseBasicParsing
  Assert-Sha256 $nodeZip $nodePin.archiveSha256
  $nodeExtract = Join-Path $work 'node'
  Expand-Archive -LiteralPath $nodeZip -DestinationPath $nodeExtract -Force
  $nodeRoot = Join-Path $nodeExtract "node-$nodeVer-win-x64"
  $nodeExe = Join-Path $nodeRoot 'node.exe'
  Assert-Sha256 $nodeExe $nodePin.sha256
  Copy-Item -LiteralPath $nodeExe -Destination (Join-Path $nodeDir 'node.exe') -Force
  Write-Output "fetched node $nodeVer"

  # Replaced on every run so npm follows a node pin change.
  $npmDest = Join-Path $nodeDir 'npm'
  if (Test-Path $npmDest) { Remove-Item -Recurse -Force $npmDest }
  Copy-Item -Recurse -Force -LiteralPath (Join-Path $nodeRoot 'node_modules\npm') -Destination $npmDest
  Write-Output "fetched npm from node $nodeVer"

  $ffPin = Get-Content -Raw (Join-Path $here 'ffmpeg-pin.json') | ConvertFrom-Json
  $ffZip = Join-Path $work (Split-Path -Leaf $ffPin.source)
  Invoke-WebRequest -Uri $ffPin.source -OutFile $ffZip -UseBasicParsing
  Assert-Sha256 $ffZip $ffPin.archiveSha256
  $ffExtract = Join-Path $work 'ffmpeg'
  Expand-Archive -LiteralPath $ffZip -DestinationPath $ffExtract -Force

  foreach ($tool in 'ffmpeg', 'ffprobe') {
    $found = Get-ChildItem -Path $ffExtract -Recurse -Filter "$tool.exe" -File | Select-Object -First 1
    if (-not $found) { throw "$tool.exe missing from $($ffPin.source)" }
    Assert-Sha256 $found.FullName $ffPin.$tool.sha256
    Copy-Item -LiteralPath $found.FullName -Destination (Join-Path $ffmpegDir "$tool.exe") -Force
    Write-Output "fetched $tool $($ffPin.version)"
  }
}
finally {
  if (Test-Path $work) { Remove-Item -Recurse -Force $work }
}
