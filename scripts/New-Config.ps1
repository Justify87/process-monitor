param(
    [string]$Destination = (Join-Path $PWD 'config.toml')
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Destination) { throw 'Refusing to overwrite an existing configuration.' }
$bytes = New-Object byte[] 32
$rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
$token = ([System.BitConverter]::ToString($bytes)).Replace('-', '').ToLowerInvariant()
$template = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../config.example.toml')
$template.Replace('REPLACE_WITH_RANDOM_64_HEX_CHARACTERS', $token) | Set-Content -LiteralPath $Destination -Encoding UTF8
# Windows PowerShell 5.1 writes a UTF-8 BOM; strip it for TOML parsers.
$fullPath = (Resolve-Path -LiteralPath $Destination).Path
$content = [IO.File]::ReadAllText($fullPath)
[IO.File]::WriteAllText($fullPath, $content, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "Created $fullPath. Restrict its ACL and edit the application paths."
