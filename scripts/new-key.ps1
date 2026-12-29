# Makes the key that signs the updates. It is done only once.
#
# The private half stays in Documents/moment-clave and must never be published.
# The public half is printed, to be written in src/update.rs.
# Keep this file ASCII-only: Windows PowerShell 5.1 misreads UTF-8 without BOM.
param([string]$Folder = (Join-Path ([Environment]::GetFolderPath("MyDocuments")) "moment-clave"))
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Core

$file = Join-Path $Folder "clave-privada.txt"
# Without the first key, nobody could update from the versions already out.
if (Test-Path -LiteralPath $file) { throw "$file already exists. It is not replaced." }

# A real null as the name, so Windows does not keep a copy of the key.
$options = New-Object Security.Cryptography.CngKeyCreationParameters
$options.ExportPolicy = [Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
$key = [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $options)
try {
    $private = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
    $public = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
}
finally { $key.Dispose() }

New-Item -ItemType Directory -Force $Folder | Out-Null
[IO.File]::WriteAllText($file, [Convert]::ToBase64String($private))
$note = @"
Esta carpeta tiene la clave que firma las actualizaciones de moment.

- No la compartas ni la subas a internet, tampoco a GitHub.
- Guarda una copia en un pendrive. Si se pierde, tus amigos no van a poder
  actualizar desde la app y habria que pasarles una version nueva a mano.
"@
[IO.File]::WriteAllText((Join-Path $Folder "LEEME.txt"), $note)

# The first 8 bytes only say what kind of key it is.
-join ($public[8..71] | ForEach-Object { $_.ToString("x2") })
