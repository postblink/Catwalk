# Run from Windows PowerShell 5.1. No signing, certificate changes, install, or launch.
# Omit -SdkBin to run rejection cases only; supply it to exercise MakeAppx too.
[CmdletBinding()]
param([string] $SdkBin, [string] $Exe)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Join-Path ([IO.Path]::GetTempPath()) ('catwalk-package-tests-' + [guid]::NewGuid())
$materials = Join-Path $root 'reviewed inputs'
$out = Join-Path $root 'catwalk contract.msix'
$pack = Join-Path $PSScriptRoot 'store-package.ps1'
$project = Split-Path $PSScriptRoot -Parent
$names = 'Catwalk-source.zip', 'ComponentSources.zip', 'Source.txt', 'ThirdPartyNotices.txt', 'WebView2-LICENSE.txt', 'WebView2-NOTICE.txt'
if ($SdkBin -and -not $Exe) { throw 'Supply a built catwalk.exe with -Exe when testing MakeAppx.' }

function New-Zip($path, [string[]] $entries, [int] $attributes = 0) {
  if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
  $zip = [IO.Compression.ZipFile]::Open($path, 'Create')
  try {
    foreach ($name in $entries) {
      $entry = $zip.CreateEntry($name)
      $entry.ExternalAttributes = $attributes
      if (-not $name.EndsWith('/')) {
        $stream = $entry.Open()
        try { $stream.WriteByte(42) } finally { $stream.Dispose() }
      }
    }
  } finally { $zip.Dispose() }
}

function Reset-Materials {
  Get-ChildItem -LiteralPath $materials -Force | Remove-Item -Force
  foreach ($name in $names) {
    $path = Join-Path $materials $name
    if ($name.EndsWith('.zip')) { New-Zip $path @('source/', 'source/main.rs') }
    else { Set-Content -LiteralPath $path -Value 'Synthetic QA fixture, not for release.' }
  }
}

function Expect-Rejection($label, [hashtable] $inputs, [string] $message) {
  $failure = $null
  try { & $pack -Exe $Exe -Out $out @inputs } catch { $failure = $_ }
  if (-not $failure -or $failure.Exception.Message -notlike "*$message*") {
    throw "$label did not fail as expected: $failure"
  }
  if ((Get-Content -LiteralPath $out -Raw) -cne 'sentinel') { throw "$label changed the output." }
  Write-Host "PASS: $label"
}

function Get-Hash($path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash }

function Assert-Package([string] $path, [string] $version) {
  $unpacked = Join-Path $root ('unpacked-' + $version)
  $makeAppx = Join-Path $SdkBin 'makeappx.exe'
  & $makeAppx unpack /p $path /d $unpacked
  if ($LASTEXITCODE) { throw "MakeAppx unpack failed: $LASTEXITCODE" }
  $expected = @('AppxManifest.xml', 'AppxBlockMap.xml', '[Content_Types].xml', 'catwalk.exe', 'LICENSE.txt', 'PRIVACY.md',
    'Assets/StoreLogo.png', 'Assets/Square44x44Logo.png', 'Assets/Square150x150Logo.png') + $names
  $actual = Get-ChildItem -LiteralPath $unpacked -Force -File -Recurse | ForEach-Object {
    $_.FullName.Substring($unpacked.Length + 1).Replace('\', '/')
  }
  # MakeAppx unpack may omit generated footprint files; inspect the archive's inventory as well.
  $archive = [IO.Compression.ZipFile]::OpenRead($path)
  try {
    $entries = @($archive.Entries | Where-Object { $_.Name } | ForEach-Object { $_.FullName.Replace('\', '/') })
    if (Compare-Object $expected $entries -CaseSensitive) { throw "Unexpected package inventory: $entries" }
  } finally { $archive.Dispose() }
  $payload = @{'catwalk.exe' = $Exe; 'LICENSE.txt' = "$project/LICENSE"; 'PRIVACY.md' = "$project/PRIVACY.md"}
  foreach ($name in $names) { $payload[$name] = Join-Path $materials $name }
  foreach ($logo in 'StoreLogo', 'Square44x44Logo', 'Square150x150Logo') {
    $payload["Assets/$logo.png"] = "$project/src-tauri/icons/$logo.png"
  }
  foreach ($name in $payload.Keys) {
    if ($name -cnotin $actual -or (Get-Hash (Join-Path $unpacked $name)) -ne (Get-Hash $payload[$name])) {
      throw "Payload mismatch: $name"
    }
  }
  [xml] $manifest = Get-Content -LiteralPath "$unpacked/AppxManifest.xml" -Raw
  $identity = Get-Content -LiteralPath "$project/src-tauri/store/identity.json" -Raw | ConvertFrom-Json
  $node = $manifest.Package.Identity
  if ($node.Version -cne $version -or $node.Name -cne $identity.name -or $node.Publisher -cne $identity.publisher -or
      $node.ProcessorArchitecture -cne 'x64' -or $manifest.Package.Applications.Application.Executable -cne 'catwalk.exe') {
    throw 'Unexpected manifest identity, version, architecture, or executable.'
  }
  Write-Host "PASS: MSIX $version inventory, manifest, and payload hashes"
}

New-Item -ItemType Directory -Path $root | Out-Null
try {
  New-Item -ItemType Directory -Path $materials | Out-Null
  if (-not $Exe) {
    $Exe = Join-Path $root 'negative-only.exe'
    Set-Content -LiteralPath $Exe -Value 'No pack operation should run.'
  }
  [IO.File]::WriteAllText($out, 'sentinel')
  Expect-Rejection 'missing -Materials' @{} 'requires -Materials'
  $inputs = @{Materials = $materials}
  Reset-Materials
  Expect-Rejection 'smoke cannot take release materials' @{Materials = $materials; Test = $true} 'smoke mode'
  Expect-Rejection 'smoke cannot take QA version' @{Test = $true; LocalQaVersion = $true} 'smoke mode'
  Remove-Item -LiteralPath "$materials/Source.txt"
  Expect-Rejection 'missing file' $inputs 'exactly'
  Reset-Materials
  New-Item -ItemType Directory -Path "$materials/surplus" | Out-Null
  Expect-Rejection 'extra directory' $inputs 'exactly'
  Remove-Item -LiteralPath "$materials/surplus"
  [IO.File]::WriteAllText("$materials/Source.txt", " `r`n")
  Expect-Rejection 'blank notice' $inputs 'empty'
  Reset-Materials
  $linked = Join-Path $root 'linked materials'
  New-Item -ItemType Junction -Path $linked -Target $materials | Out-Null
  try { Expect-Rejection 'linked materials directory' @{Materials = $linked} 'link' }
  finally {
    # Windows PowerShell 5.1 Remove-Item can traverse junctions; delete the link only.
    [IO.Directory]::Delete($linked)
  }
  $target = Join-Path $root 'external notice.txt'
  Move-Item -LiteralPath "$materials/Source.txt" -Destination $target
  New-Item -ItemType HardLink -Path "$materials/Source.txt" -Target $target | Out-Null
  try { Expect-Rejection 'hard-linked material' $inputs 'link' }
  finally { [IO.File]::Delete("$materials/Source.txt") }
  Reset-Materials
  $sourceZip = Join-Path $materials 'Catwalk-source.zip'
  foreach ($name in '../escape', 'dir\..\escape', '/absolute', 'C:\absolute', 'dir/file:stream', 'dir/CON.txt', 'dir/file. ') {
    New-Zip $sourceZip @($name)
    Expect-Rejection "unsafe archive member $name" $inputs 'unsafe archive path'
  }
  foreach ($name in 'src/.git/config', 'root/.env.local', 'src/key.pfx', 'secrets/credentials.json') {
    New-Zip $sourceZip @($name)
    Expect-Rejection "private source member $name" $inputs 'private source path'
  }
  New-Zip $sourceZip @('src/Main.rs', 'SRC/main.rs')
  Expect-Rejection 'case-insensitive duplicate' $inputs 'conflicting archive path'
  New-Zip $sourceZip @('src/file/nested.rs', 'src/file')
  Expect-Rejection 'file versus implied directory' $inputs 'conflicting archive path'
  New-Zip $sourceZip @('link') (-1610612736) # Unix S_IFLNK in the high word
  Expect-Rejection 'ZIP symlink' $inputs 'link or special'
  New-Zip $sourceZip @('only-dir/')
  Expect-Rejection 'directory-only ZIP' $inputs 'no nonempty files'
  Reset-Materials
  Set-Content -LiteralPath "$materials/ComponentSources.zip" -Value 'not a zip'
  Expect-Rejection 'malformed component ZIP' $inputs 'invalid ZIP'
  Reset-Materials
  Expect-Rejection 'invalid explicit SDK directory' @{Materials = $materials; SdkBin = "$root/missing-sdk"} 'SDK bin'
  $fakeSdk = Join-Path $root 'untrusted-sdk'
  New-Item -ItemType Directory -Path $fakeSdk | Out-Null
  Set-Content -LiteralPath "$fakeSdk/makeappx.exe" -Value 'Not an SDK binary.'
  Expect-Rejection 'untrusted SDK executable' @{Materials = $materials; SdkBin = $fakeSdk} 'valid Microsoft Authenticode signature'

  if ($SdkBin) {
    $own = [version] (Get-Content -LiteralPath "$project/src-tauri/tauri.conf.json" -Raw | ConvertFrom-Json).version
    & $pack -Exe $Exe -Out $out -Materials $materials -SdkBin $SdkBin
    Assert-Package $out "$($own.Major + 1).$($own.Minor).$($own.Build).0"
    $qaOut = Join-Path $root 'catwalk local.qa.msix'
    & $pack -Exe $Exe -Out $qaOut -Materials $materials -SdkBin $SdkBin -LocalQaVersion
    Assert-Package $qaOut '1.2.106.0'
  } else { Write-Host 'SKIP: MakeAppx round trips (supply -SdkBin and -Exe).' }
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
