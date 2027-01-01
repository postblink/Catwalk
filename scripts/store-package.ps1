# Packs a built catwalk.exe for the Microsoft Store. Normal output is unsigned.
#   scripts/store-package.ps1 -Exe <catwalk.exe> -Out <Catwalk.msix> -Materials <reviewed-folder>
# -Test is the disposable CI install smoke test. It changes local certificate
# trust, omits release materials, and retains no package at -Out or elsewhere.
[CmdletBinding()]
param(
  [Parameter(Mandatory)] [string] $Exe,
  [Parameter(Mandatory)] [string] $Out,
  [switch] $Test,
  [string] $Materials,
  [string] $SdkBin,
  [switch] $LocalQaVersion
)
$ErrorActionPreference = 'Stop'

function Assert-NotLink($item) {
  if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.LinkType) {
    throw "Links are not allowed: $($item.FullName)"
  }
}

function Get-PlainDirectory([string] $path, [string] $label) {
  $dir = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
  if ($dir -isnot [IO.DirectoryInfo]) { throw "$label must be an existing filesystem directory: $path" }
  for ($ancestor = $dir; $ancestor; $ancestor = $ancestor.Parent) { Assert-NotLink $ancestor }
  return $dir
}

function Assert-SafeZip([string] $path, [switch] $SourceArchive) {
  try { $zip = [IO.Compression.ZipFile]::OpenRead($path) }
  catch { throw "Invalid ZIP '$path': $($_.Exception.Message)" }
  try {
    $comparer = [StringComparer]::OrdinalIgnoreCase
    $files = [Collections.Generic.HashSet[string]]::new($comparer)
    $dirs = [Collections.Generic.HashSet[string]]::new($comparer)
    $explicitDirs = [Collections.Generic.HashSet[string]]::new($comparer)
    $hasContent = $false
    foreach ($entry in $zip.Entries) {
      $name = $entry.FullName.Replace('\', '/')
      $directory = $name.EndsWith('/')
      if ($directory) { $name = $name.Substring(0, $name.Length - 1) }
      $parts = $name.Split('/')
      $prefix = ''
      for ($i = 0; $i -lt $parts.Length; $i++) {
        $part = $parts[$i]
        if (-not $part -or $part -match '[\x00-\x1f\x7f<>:"|?*]|[. ]$|^(CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[0-9\u00b9\u00b2\u00b3]|LPT[0-9\u00b9\u00b2\u00b3]) *(\.|$)') {
          throw "Unsafe archive path in '$path': $($entry.FullName)"
        }
        if ($SourceArchive -and $part -match '^(\.git|\.svn|\.hg|\.ssh|\.aws|\.gnupg|\.claude|\.codex|\.hermes|\.env(\..*)?|\.npmrc|\.netrc|secrets?|credentials(\..*)?|id_(rsa|dsa|ecdsa|ed25519)(\..*)?)$|\.(pfx|p12|pem|key|kdbx|sqlite3?|db)$') {
          throw "Private source path in '$path': $($entry.FullName)"
        }
        $prefix += $part
        if ($i -lt $parts.Length - 1 -or $directory) {
          if ($files.Contains($prefix)) { throw "Conflicting archive path in '$path': $name" }
          [void] $dirs.Add($prefix)
          $prefix += '/'
        }
      }
      $unixType = ($entry.ExternalAttributes -shr 16) -band 0xf000
      $expectedType = if ($directory) { 0x4000 } else { 0x8000 }
      if (($entry.ExternalAttributes -band 0x400) -or ($unixType -and $unixType -ne $expectedType) -or
          (!$directory -and ($entry.ExternalAttributes -band 0x10))) {
        throw "Archive link or special entry in '$path': $name"
      }
      if ($directory) {
        if (-not $explicitDirs.Add($name)) { throw "Conflicting archive path in '$path': $name" }
        if ($entry.Length) { throw "Unsafe archive path in '$path': directory has content: $name" }
      } else {
        if ($dirs.Contains($name) -or -not $files.Add($name)) { throw "Conflicting archive path in '$path': $name" }
        if ($entry.Length -gt 0) { $hasContent = $true }
      }
    }
    if (-not $hasContent) { throw "ZIP has no nonempty files: $path" }
  } finally { $zip.Dispose() }
}

function Copy-ReviewedMaterials([string] $path, [string] $stage) {
  Add-Type -AssemblyName System.IO.Compression
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $dir = Get-PlainDirectory $path 'Materials'
  $required = 'Catwalk-source.zip', 'ComponentSources.zip', 'Source.txt', 'ThirdPartyNotices.txt', 'WebView2-LICENSE.txt', 'WebView2-NOTICE.txt'
  $items = @(Get-ChildItem -LiteralPath $dir.FullName -Force)
  if ($items.Count -ne $required.Count -or (Compare-Object $required @($items.Name) -CaseSensitive)) {
    throw ('Materials must contain exactly: ' + ($required -join ', '))
  }
  foreach ($item in $items) {
    Assert-NotLink $item
    if ($item -isnot [IO.FileInfo] -or $item.Length -eq 0) { throw "Material is not a nonempty regular file: $($item.Name)" }
    $copy = Join-Path $stage $item.Name
    [IO.File]::Copy($item.FullName, $copy)
    if ($item.Extension -eq '.zip') {
      Assert-SafeZip $copy -SourceArchive:($item.Name -ceq 'Catwalk-source.zip')
    } elseif ([string]::IsNullOrWhiteSpace([IO.File]::ReadAllText($copy))) {
      throw "Material is empty: $($item.Name)"
    }
  }
}

function Get-VerifiedSdkTool([IO.DirectoryInfo] $dir, [string] $name) {
  $tool = Get-Item -LiteralPath (Join-Path $dir.FullName $name) -Force -ErrorAction SilentlyContinue
  if ($tool -isnot [IO.FileInfo]) { throw "SDK bin is missing $name`: $($dir.FullName)" }
  Assert-NotLink $tool
  $signature = Get-AuthenticodeSignature -LiteralPath $tool.FullName
  if ($signature.Status -ne 'Valid' -or -not $signature.SignerCertificate -or
      $signature.SignerCertificate.GetNameInfo('SimpleName', $false) -notin 'Microsoft Corporation', 'Microsoft Windows') {
    throw "SDK tool does not have a valid Microsoft Authenticode signature: $($tool.FullName)"
  }
  return $tool.FullName
}

if ($Test) {
  if ($PSBoundParameters.ContainsKey('Materials') -or $LocalQaVersion) {
    throw 'The CI smoke mode cannot be combined with -Materials or -LocalQaVersion.'
  }
  Write-Warning 'CI smoke only: incomplete, disposable package; no -Out artifact. Run only on a disposable Windows runner: this changes certificate trust and installs and launches Catwalk.'
} elseif (-not $Materials) {
  throw 'Unsigned Store packaging requires -Materials with the six reviewed inputs.'
}

$source = Join-Path $PSScriptRoot '../src-tauri'
$identity = Get-Content -LiteralPath "$source/store/identity.json" -Raw | ConvertFrom-Json
# The default Store mapping adds one to the major version and sets revision to 0.
$own = [version] (Get-Content -LiteralPath "$source/tauri.conf.json" -Raw | ConvertFrom-Json).version
$version = "$($own.Major + 1).$($own.Minor).$($own.Build).0"
if ($LocalQaVersion) {
  $version = '1.2.106.0'
  Write-Warning "Local QA only: Store version override $version; do not submit this package."
}

$scratch = Join-Path ([IO.Path]::GetTempPath()) ('catwalk-store-' + [guid]::NewGuid())
$staging = Join-Path $scratch 'payload'
$packagePath = Join-Path $scratch 'Catwalk.unsigned.msix'
if ($Test) { $packagePath = Join-Path $scratch 'Catwalk.smoke.msix' }
New-Item -ItemType Directory "$staging/Assets" | Out-Null
try {
  if (-not $Test) { Copy-ReviewedMaterials $Materials $staging }
  if ($PSBoundParameters.ContainsKey('SdkBin')) {
    $kitDir = Get-PlainDirectory $SdkBin 'SDK bin'
    $makeAppx = Get-VerifiedSdkTool $kitDir 'makeappx.exe'
    if ($Test) { $signTool = Get-VerifiedSdkTool $kitDir 'signtool.exe' }
  } else {
    $kit = Get-ChildItem "${env:ProgramFiles(x86)}/Windows Kits/10/bin/10.*/x64/makeappx.exe" |
      Sort-Object { [version] $_.Directory.Parent.Name } | Select-Object -Last 1
    if (-not $kit) { throw 'The Windows SDK is needed for makeappx.exe.' }
    $makeAppx = $kit.FullName
    if ($Test) { $signTool = Join-Path $kit.DirectoryName 'signtool.exe' }
  }
  if (-not $Test) {
    $outPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
    if ([IO.Path]::GetExtension($outPath) -ne '.msix') { throw '-Out must have an .msix extension.' }
    [void] (Get-PlainDirectory ([IO.Path]::GetDirectoryName($outPath)) 'Output parent')
    $existing = Get-Item -LiteralPath $outPath -Force -ErrorAction SilentlyContinue
    if ($existing) { Assert-NotLink $existing }
  }
  Copy-Item -LiteralPath $Exe -Destination "$staging/catwalk.exe"
  Copy-Item -LiteralPath "$PSScriptRoot/../LICENSE" -Destination "$staging/LICENSE.txt"
  Copy-Item -LiteralPath "$PSScriptRoot/../PRIVACY.md" -Destination "$staging/PRIVACY.md"
  foreach ($logo in 'StoreLogo', 'Square44x44Logo', 'Square150x150Logo') {
    Copy-Item -LiteralPath "$source/icons/$logo.png" -Destination "$staging/Assets"
  }
  $manifest = Get-Content -LiteralPath "$source/store/AppxManifest.xml" -Raw
  $values = @{
    NAME = $identity.name; PUBLISHER = $identity.publisher; VERSION = $version
    DISPLAY_NAME = $identity.displayName; PUBLISHER_NAME = $identity.publisherName
  }
  foreach ($key in $values.Keys) {
    $manifest = $manifest.Replace("{$key}", [Security.SecurityElement]::Escape($values[$key]))
  }
  [IO.File]::WriteAllText("$staging/AppxManifest.xml", $manifest)
  & $makeAppx pack /d $staging /p $packagePath
  if ($LASTEXITCODE) { throw "makeappx failed ($LASTEXITCODE)." }
  if ((Get-Item -LiteralPath $packagePath).Length -eq 0) { throw 'makeappx produced an empty package.' }
  if (-not $Test) {
    [IO.File]::Copy($packagePath, $outPath, $true)
    Write-Host "Unsigned MSIX ($version): $outPath"
    return
  }

  $data = Join-Path $env:USERPROFILE '.catwalk/catwalk.db'
  if (Test-Path $data) { throw "$data is already there, so this check would prove nothing." }
  $certificate = New-SelfSignedCertificate -Type Custom -Subject $identity.publisher -KeyUsage DigitalSignature `
    -CertStoreLocation Cert:\CurrentUser\My -FriendlyName 'Catwalk Store test' `
    -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}'
  $file = Join-Path $scratch 'Catwalk.smoke.cer'
  Export-Certificate -Cert $certificate -FilePath $file | Out-Null
  Import-Certificate -FilePath $file -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
  & $signTool sign /fd SHA256 /sha1 $certificate.Thumbprint $packagePath
  if ($LASTEXITCODE) { throw "signtool failed ($LASTEXITCODE)." }

  Add-AppxPackage -Path $packagePath
  $package = Get-AppxPackage -Name $identity.name
  Start-Process "shell:AppsFolder\$($package.PackageFamilyName)!Catwalk"
  for ($i = 0; $i -lt 60 -and -not (Test-Path $data); $i++) { Start-Sleep 1 }
  if (-not (Test-Path $data)) { throw 'Catwalk started from the package but made no library in the home folder.' }
  Start-Sleep 5
  $running = Get-Process catwalk -ErrorAction SilentlyContinue
  if (-not $running) { throw 'Catwalk closed again right after starting.' }
  $running | Stop-Process -Force
  Start-Sleep 2
  Remove-AppxPackage -Package $package.PackageFullName
  if (-not (Test-Path $data)) { throw 'Uninstalling deleted the library.' }
  Write-Host "CI smoke passed for $($package.PackageFullName): installed, started and uninstalled; the library is still there."
} finally {
  Remove-Item -LiteralPath $scratch -Recurse -Force
}
