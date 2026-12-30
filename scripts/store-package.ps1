# Packs a built catwalk.exe for the Microsoft Store.
#
#   scripts/store-package.ps1 -Exe <catwalk.exe> -Out <Catwalk.msix> [-Test]
#
# The package is left unsigned, because the Store signs it. With -Test it's signed
# with a throwaway certificate, installed on this PC, started, and checked. That
# trusts the certificate machine-wide, so only use -Test on a disposable PC.
param(
  [Parameter(Mandatory)] [string] $Exe,
  [Parameter(Mandatory)] [string] $Out,
  [switch] $Test
)
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri'
$identity = Get-Content "$source/store/identity.json" -Raw | ConvertFrom-Json

# The Store doesn't take versions that start with 0, or a fourth part other than
# 0. Adding one to the first part satisfies both and keeps the order: 0.2.0 is
# packed as 1.2.0.0, and 1.0.0 as 2.0.0.0. The app still shows its own version.
$own = [version] (Get-Content "$source/tauri.conf.json" -Raw | ConvertFrom-Json).version
$version = "$($own.Major + 1).$($own.Minor).$($own.Build).0"

$kit = Get-ChildItem "${env:ProgramFiles(x86)}/Windows Kits/10/bin/10.*/x64/makeappx.exe" |
  Sort-Object { [version] $_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $kit) { throw 'The Windows SDK is needed for makeappx.exe.' }

$staging = Join-Path ([IO.Path]::GetTempPath()) "catwalk-store-$PID"
New-Item -ItemType Directory "$staging/Assets" | Out-Null
try {
  Copy-Item $Exe "$staging/catwalk.exe"
  Copy-Item "$PSScriptRoot/../LICENSE" "$staging/LICENSE.txt"
  foreach ($logo in 'StoreLogo', 'Square44x44Logo', 'Square150x150Logo') {
    Copy-Item "$source/icons/$logo.png" "$staging/Assets"
  }
  $manifest = Get-Content "$source/store/AppxManifest.xml" -Raw
  $values = @{
    NAME = $identity.name; PUBLISHER = $identity.publisher; VERSION = $version
    DISPLAY_NAME = $identity.displayName; PUBLISHER_NAME = $identity.publisherName
  }
  foreach ($key in $values.Keys) {
    $manifest = $manifest.Replace("{$key}", [Security.SecurityElement]::Escape($values[$key]))
  }
  [IO.File]::WriteAllText("$staging/AppxManifest.xml", $manifest)
  & $kit.FullName pack /o /d $staging /p $Out
  if ($LASTEXITCODE) { throw 'makeappx failed.' }
} finally {
  Remove-Item $staging -Recurse -Force
}
if (-not $Test) { return }

$signed = [IO.Path]::ChangeExtension($Out, '.test.msix')
Copy-Item $Out $signed
$certificate = New-SelfSignedCertificate -Type Custom -Subject $identity.publisher -KeyUsage DigitalSignature `
  -CertStoreLocation Cert:\CurrentUser\My -FriendlyName 'Catwalk Store test' `
  -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}'
$file = Join-Path ([IO.Path]::GetTempPath()) 'catwalk-store-test.cer'
Export-Certificate -Cert $certificate -FilePath $file | Out-Null
Import-Certificate -FilePath $file -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
& "$($kit.DirectoryName)/signtool.exe" sign /fd SHA256 /sha1 $certificate.Thumbprint $signed
if ($LASTEXITCODE) { throw 'signtool failed.' }

$data = Join-Path $env:USERPROFILE '.catwalk/catwalk.db'
if (Test-Path $data) { throw "$data is already there, so this check would prove nothing." }
Add-AppxPackage -Path $signed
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
Write-Host "Installed, started and uninstalled $($package.PackageFullName). The library is still there."
