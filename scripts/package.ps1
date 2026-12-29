# Makes the ZIP in dist/: moment.exe, FFmpeg, the guide and the licenses.
# Keep this file ASCII-only: Windows PowerShell 5.1 misreads UTF-8 without BOM.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$exe = Join-Path $root "target/release/moment.exe"
if (-not (Test-Path -LiteralPath $exe)) { throw "Build it first: scripts/build.ps1" }
$version = [regex]::Match((Get-Content -Raw (Join-Path $root "Cargo.toml")), '(?m)^version = "(.+?)"').Groups[1].Value

$content = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
if ($content.Contains("VCRUNTIME140")) {
    throw "moment.exe needs the Visual C++ runtime. Clear RUSTFLAGS and build again."
}
if ($content.IndexOf($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
    throw "moment.exe says where the folders of this PC are. Build it with scripts/build.ps1."
}
$zip = Join-Path $root "dist/moment-$version.zip"
if (Test-Path -LiteralPath $zip) { throw "$zip already exists. Change the version in Cargo.toml." }

$stage = Join-Path ([IO.Path]::GetTempPath()) ("moment-" + [Guid]::NewGuid().ToString("N"))
try {
    New-Item -ItemType Directory -Force (Join-Path $stage "LICENSES"), (Split-Path $zip) | Out-Null
    Copy-Item -LiteralPath $exe, (Join-Path $root "package/LEEME.txt") $stage
    Copy-Item -LiteralPath (Join-Path $root "ffmpeg") $stage -Recurse
    Copy-Item -LiteralPath (Join-Path $root "THIRD_PARTY_LICENSES/Inter-OFL.txt"), (Join-Path $root "THIRD_PARTY_LICENSES/Prompt-OFL.txt") (Join-Path $stage "LICENSES")
    Copy-Item -LiteralPath (Join-Path $root "LICENSE") (Join-Path $stage "LICENSES/moment-MIT.txt")
    Copy-Item -LiteralPath (Join-Path $root "THIRD_PARTY_NOTICES.txt") $stage
    & (Join-Path $PSScriptRoot "collect-licenses.ps1") -OutputDirectory (Join-Path $stage "LICENSES")
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
}
finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
Write-Host $zip
Write-Host "SHA-256 $((Get-FileHash -LiteralPath $zip).Hash.ToLowerInvariant())"