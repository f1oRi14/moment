# Writes the license texts of every Rust library inside moment.exe to one file,
# plus the notices of the Rust standard library. Fails if a library has no text.
# Keep this file ASCII-only: Windows PowerShell 5.1 misreads UTF-8 without BOM.
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$OutputDirectory)

$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$texts = Join-Path $repoRoot "THIRD_PARTY_LICENSES"
$target = "x86_64-pc-windows-msvc"
$utf8 = New-Object System.Text.UTF8Encoding($false)

$cargo = Get-Command cargo -ErrorAction SilentlyContinue
$bin = if ($cargo) { Split-Path $cargo.Source } else { Join-Path $env:USERPROFILE ".cargo\bin" }

# Libraries published without their license file. The texts come from their
# repositories. Dual-licensed ones are used under Apache-2.0.
$published = [ordered]@{
    '^accesskit(_|$)'  = @("Apache-2.0.txt", "accesskit-Chromium-LICENSE.txt")
    '^lyon_'           = @("Apache-2.0.txt")
    '^clipboard-win$'  = @("BSL-1.0.txt")
    '^taffy$'          = @("taffy-LICENSE.txt")
}

Push-Location $repoRoot
try {
    # Procedural macros run only while compiling and are not in the executable.
    $tree = & "$bin\cargo.exe" tree --locked -p moment -e "normal,no-proc-macro" --target $target --prefix none -f "{p}|{l}"
    if ($LASTEXITCODE -ne 0) { throw "cargo tree failed" }
    $json = & "$bin\cargo.exe" metadata --locked --format-version 1 --filter-platform $target
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
    $sysroot = & "$bin\rustc.exe" --print sysroot
    if ($LASTEXITCODE -ne 0) { throw "rustc failed" }
}
finally { Pop-Location }

Add-Type -AssemblyName System.Web.Extensions
$serializer = New-Object System.Web.Script.Serialization.JavaScriptSerializer
$serializer.MaxJsonLength = [int]::MaxValue
$serializer.RecursionLimit = 200
$packages = @{}
foreach ($package in $serializer.DeserializeObject(($json -join ""))["packages"]) {
    $packages["$($package.name) v$($package.version)"] = $package
}

function Find-LicenseFile($Package) {
    $folder = Split-Path $Package.manifest_path
    $files = @(Get-ChildItem -LiteralPath $folder -File)
    $files += @(Get-ChildItem -LiteralPath $folder -Directory |
        Where-Object { $_.Name -match '^LICENSES?$' } | Get-ChildItem -File -Recurse)
    $files = @($files | Where-Object {
            $_.Directory.Name -match '^LICENSES?$' -or
            $_.Name -match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)'
        })
    if ($Package.license -match 'Slint-Royalty-free') {
        return @($files | Where-Object { $_.Name -match 'Royalty-free' })
    }
    # Where MIT is one of the choices, its text and any extra notice suffice.
    $choices = $Package.license -notmatch '\bAND\b' -and $Package.license -match '\bMIT\b'
    $mit = @($files | Where-Object { $_.Name -match 'MIT' })
    if ($choices -and $mit.Count -gt 0) {
        return $mit + @($files | Where-Object { $_.Name -match '^(NOTICE|COPYRIGHT)|THIRD-PARTY' })
    }
    return $files
}

$groups = [ordered]@{}
$libraries = @($tree | ForEach-Object { ($_ -split '\|')[0] -replace '^(\S+ v\S+).*', '$1' } |
    Where-Object { $_ -notmatch '^moment v' } | Sort-Object -Unique)
foreach ($library in $libraries) {
    $package = $packages[$library]
    if (-not $package) { throw "Unknown library: $library" }
    $files = @(Find-LicenseFile $package)
    if ($files.Count -eq 0) {
        $rule = $published.Keys | Where-Object { $package.name -match $_ } | Select-Object -First 1
        if (-not $rule) { throw "$library has no license file. Add its text to THIRD_PARTY_LICENSES." }
        $files = @($published[$rule] | ForEach-Object { Get-Item -LiteralPath (Join-Path $texts $_) })
    }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (-not $text) { throw "Empty license file: $($file.FullName)" }
        $key = $text -replace '\s+', ' '
        if (-not $groups.Contains($key)) {
            $groups[$key] = @{ Text = $text; Users = New-Object System.Collections.Generic.List[string] }
        }
        $user = "$($package.name) $($package.version) - $($package.license) - https://crates.io/crates/$($package.name)/$($package.version)"
        if (-not $groups[$key].Users.Contains($user)) { $groups[$key].Users.Add($user) }
    }
}

$line = "=" * 78
$out = New-Object System.Text.StringBuilder
[void]$out.AppendLine("Rust libraries inside moment.exe: $($libraries.Count)")
[void]$out.AppendLine("Each block lists the libraries that a license text applies to. Their source")
[void]$out.AppendLine("code is available, unmodified, at the crates.io address next to each one.")
[void]$out.AppendLine("Where a library offers several licenses, moment uses it under the one whose")
[void]$out.AppendLine("text is included here. Slint is used under its Royalty-free License 2.0.")
foreach ($group in $groups.Values) {
    [void]$out.AppendLine().AppendLine($line)
    foreach ($user in $group.Users) { [void]$out.AppendLine($user) }
    [void]$out.AppendLine($line).AppendLine().AppendLine($group.Text)
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$text = $out.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n")
[IO.File]::WriteAllText((Join-Path $OutputDirectory "Rust-libraries.txt"), $text, $utf8)
Copy-Item -LiteralPath (Join-Path $sysroot "share\doc\rust\COPYRIGHT-library.html") `
    -Destination (Join-Path $OutputDirectory "Rust-standard-library.html")
Write-Host "Licenses collected: $($libraries.Count) libraries, $($groups.Count) texts"