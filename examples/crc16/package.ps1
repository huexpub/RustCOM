$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    cargo build --release --locked --offline -p rustcom-crc16
    if ($LASTEXITCODE) { throw 'CRC plugin build failed' }
    $target = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $out = Join-Path $target 'release/plugins/crc16'
    New-Item -ItemType Directory -Path $out -Force | Out-Null
    Copy-Item (Join-Path $PSScriptRoot 'plugin.json') $out
    Copy-Item (Join-Path $target 'release/rustcom-crc16.exe') $out
    Write-Output $out
} finally {
    Pop-Location
}
