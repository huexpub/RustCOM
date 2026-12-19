$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    cargo build --release --locked --offline -p rustcom-xmodem
    if ($LASTEXITCODE) { throw 'XMODEM plugin build failed' }
    $target = (cargo metadata --locked --offline --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $out = Join-Path $target 'release/plugins/xmodem'
    New-Item -ItemType Directory -Path $out -Force | Out-Null
    Copy-Item (Join-Path $PSScriptRoot 'plugin.json') $out
    Copy-Item (Join-Path $target 'release/rustcom-xmodem.exe') $out
    Write-Output $out
} finally {
    Pop-Location
}
