# Downloads FFmpeg to the ffmpeg folder: the latest shared GPL build by BtbN.
# moment needs it to run, and so do the tests.
# Keep this file ASCII-only: Windows PowerShell 5.1 misreads UTF-8 without BOM.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.IO.Compression.FileSystem

$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$folder = Join-Path $root "ffmpeg"
if (Test-Path -LiteralPath $folder) { throw "$folder already exists. Delete it to download FFmpeg again." }

$asset = "ffmpeg-master-latest-win64-gpl-shared.zip"
$source = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest"
$zip = Join-Path ([IO.Path]::GetTempPath()) ("ffmpeg-" + [Guid]::NewGuid().ToString("N") + ".zip")
try {
    $list = "$zip.sha256"
    Invoke-WebRequest -UseBasicParsing "$source/checksums.sha256" -OutFile $list
    $line = Get-Content -LiteralPath $list | Where-Object { $_ -match "\s\*?$([regex]::Escape($asset))$" }
    if (-not $line) { throw "$asset is not in the list of checksums" }
    $expected = ($line -split '\s+')[0]
    Invoke-WebRequest -UseBasicParsing "$source/$asset" -OutFile $zip
    $sha256 = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
    if ($sha256 -ne $expected) { throw "The download is damaged: $sha256 instead of $expected" }

    New-Item -ItemType Directory $folder | Out-Null
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($entry in $archive.Entries) {
            # Only the programs that moment runs, with their libraries.
            if ($entry.FullName -match '/bin/(ffmpeg\.exe|ffprobe\.exe|[^/]+\.dll)$|^[^/]+/LICENSE\.txt$') {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $folder $entry.Name))
            }
        }
    }
    finally { $archive.Dispose() }
    @(
        "BtbN FFmpeg Builds", "Release tag: latest", "Asset: $asset", "SHA-256: $($sha256.ToLowerInvariant())"
        "Source: https://github.com/BtbN/FFmpeg-Builds", "FFmpeg project: https://ffmpeg.org/"
    ) | Set-Content -LiteralPath (Join-Path $folder "BUILD_INFO.txt") -Encoding ascii
}
finally { Remove-Item -LiteralPath $zip, "$zip.sha256" -Force -ErrorAction SilentlyContinue }
& (Join-Path $folder "ffmpeg.exe") -hide_banner -version | Select-Object -First 1
