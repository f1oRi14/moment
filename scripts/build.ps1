# Builds the moment.exe that is given to people.
#
# On its own, the compiler writes in the program where the folders of this PC
# are, with the name of the Windows user. Here they are replaced by short names.
# Keep this file ASCII-only: Windows PowerShell 5.1 misreads UTF-8 without BOM.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
# This takes the place of the flags in .cargo/config.toml, so they are repeated.
$flags = @(
    "-C", "target-feature=+crt-static",
    "--remap-path-prefix=$env:USERPROFILE=user",
    "--remap-path-prefix=$cargo=cargo",
    "--remap-path-prefix=$root=moment"
)
$before = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
Push-Location $root
try {
    cargo build --release --quiet
    if ($LASTEXITCODE -ne 0) { throw "The build failed" }
}
finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS = $before
}
