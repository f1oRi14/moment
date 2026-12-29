# Prepares what is uploaded to GitHub, in dist/publicar-VERSION:
#   moment.exe          what the app downloads to update itself
#   update.json         its version, size and SHA-256, signed
#   moment-VERSION.zip  for whoever does not have moment yet
# Run package.ps1 first. Keep this file ASCII-only, like the others.
param(
    [string]$KeyFile = (Join-Path ([Environment]::GetFolderPath("MyDocuments")) "moment-clave/clave-privada.txt"),
    # Only to try updates out: another version, program and folder.
    [string]$Version, [string]$Program, [string]$Output
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Core
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$trial = [bool]$Program

if (-not $Version) {
    $Version = [regex]::Match((Get-Content -Raw (Join-Path $root "Cargo.toml")), '(?m)^version = "(.+?)"').Groups[1].Value
}
if (-not $Output) { $Output = Join-Path $root "dist/publicar-$Version" }
if (Test-Path -LiteralPath $Output) { throw "$Output already exists." }
if (-not (Test-Path -LiteralPath $KeyFile)) { throw "The key is missing: $KeyFile" }
$zip = Join-Path $root "dist/moment-$Version.zip"
if (-not $trial -and -not (Test-Path -LiteralPath $zip)) { throw "Run package.ps1 first: $zip is missing" }

New-Item -ItemType Directory -Force $Output | Out-Null
$exe = Join-Path $Output "moment.exe"
if ($trial) {
    Copy-Item -LiteralPath $Program $exe
}
else {
    # The same program that is in the ZIP, not one built afterwards.
    Copy-Item -LiteralPath $zip $Output
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $archive.Entries | Where-Object { $_.FullName -eq "moment.exe" }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $exe)
    }
    finally { $archive.Dispose() }
}

$size = (Get-Item -LiteralPath $exe).Length
$sha256 = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
$blob = [Convert]::FromBase64String([IO.File]::ReadAllText($KeyFile).Trim())
$key = [Security.Cryptography.CngKey]::Import($blob, [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
$signer = New-Object Security.Cryptography.ECDsaCng($key)
try {
    $signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
    # src/update.rs builds this same text to check it.
    $text = [Text.Encoding]::ASCII.GetBytes("moment $Version $size $sha256")
    $signature = -join ($signer.SignData($text) | ForEach-Object { $_.ToString("x2") })
}
finally { $signer.Dispose(); $key.Dispose() }

$json = [ordered]@{ version = $Version; size = $size; sha256 = $sha256; signature = $signature } | ConvertTo-Json
[IO.File]::WriteAllText((Join-Path $Output "update.json"), $json)
Write-Host $Output
