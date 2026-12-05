#Requires -Version 7.0
param([AllowEmptyString()][string]$ExpectedVersion = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $metadata = cargo +stable metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $package = @((($metadata -join [Environment]::NewLine) | ConvertFrom-Json).packages | Where-Object name -eq 'process-monitor')
    if ($package.Count -ne 1) { throw 'Expected exactly one process-monitor package.' }
    $version = $package[0].version
    if ($version -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Expected X.Y.Z in Cargo.toml.' }
    if ($ExpectedVersion -and $version -cne $ExpectedVersion) { throw "Requested version $ExpectedVersion does not match Cargo.toml ($version)." }
    $out = Join-Path $root 'dist'
    if (Test-Path -LiteralPath $out) { throw 'dist already exists; remove it before packaging.' }
    New-Item -ItemType Directory -Path $out | Out-Null
    $stage = Join-Path ([IO.Path]::GetTempPath()) ('pm-package-' + [guid]::NewGuid().ToString('N'))
    $check = Join-Path ([IO.Path]::GetTempPath()) ('pm-check-' + [guid]::NewGuid().ToString('N'))
    try {
        New-Item -ItemType Directory -Path (Join-Path $stage 'scripts') -Force | Out-Null
        $expected = @('process-monitor.exe', 'Cargo.lock', 'config.example.toml', 'README.md', 'LICENSE',
            'scripts/New-Config.ps1', 'scripts/Install-Service.ps1', 'scripts/Uninstall-Service.ps1')
        Copy-Item target/release/process-monitor.exe,Cargo.lock,config.example.toml,README.md,LICENSE -Destination $stage
        Copy-Item scripts/New-Config.ps1,scripts/Install-Service.ps1,scripts/Uninstall-Service.ps1 -Destination (Join-Path $stage 'scripts')
        $asset = "process-monitor-$version-windows-x64.zip"
        $zip = Join-Path $out $asset
        Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -CompressionLevel Optimal
        Expand-Archive -LiteralPath $zip -DestinationPath $check
        foreach ($file in $expected) {
            if (!(Test-Path -LiteralPath (Join-Path $check $file) -PathType Leaf)) { throw "Package missing $file" }
        }
        $actual = @(Get-ChildItem -LiteralPath $check -File -Recurse)
        if ($actual.Count -ne $expected.Count) { throw 'Unexpected package contents.' }
        $reported = & (Join-Path $check 'process-monitor.exe') --version
        if ($LASTEXITCODE -ne 0 -or $reported -cne "process-monitor $version") { throw 'Packaged executable version mismatch.' }
        $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        [IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS.txt'), "$hash  $asset" + [char]10, [Text.Encoding]::ASCII)
        if ($env:GITHUB_ACTIONS -eq 'true') {
            if ($env:RUNNER_ARCH -ne 'X64' -or $env:RUNNER_OS -ne 'Windows') { throw 'Expected a Windows x64 runner.' }
            $compiler = & rustc +stable --version
            if ($LASTEXITCODE -ne 0) { throw 'Unable to identify Rust compiler.' }
            @{ sha = $env:GITHUB_SHA; os = $env:RUNNER_OS; arch = $env:RUNNER_ARCH; rustc = [string]$compiler } |
                ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $out 'build-info.json') -Encoding utf8NoBOM
        }
        if ($env:GITHUB_OUTPUT) { "version=$version" | Add-Content -LiteralPath $env:GITHUB_OUTPUT -Encoding utf8 }
        Write-Host "Verified package: $asset ($hash)"
    } finally {
        Remove-Item -LiteralPath $stage,$check -Recurse -Force -ErrorAction SilentlyContinue
    }
} finally { Pop-Location }
