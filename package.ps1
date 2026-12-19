param([string]$SigningKey = '', [string]$UpdateUrl = 'rustcom.exe', [string]$UpdateSigningKey = '')
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $offline = '--offline'
    $locked = '--locked'
    $release = '--release'
    cargo build $offline $locked $release -p rustcom -p rustcom-crc16 -p rustcom-xmodem
    if ($LASTEXITCODE) { throw 'Release build failed' }
    cargo build $offline $locked $release -p rustcom-plugin-host --bin plugin-pack
    if ($LASTEXITCODE) { throw 'Plugin pack tool build failed' }

    & (Join-Path $PSScriptRoot 'examples/crc16/package.ps1')
    if ($LASTEXITCODE) { throw 'CRC package failed' }
    & (Join-Path $PSScriptRoot 'examples/xmodem/package.ps1')
    if ($LASTEXITCODE) { throw 'XMODEM package failed' }
    & (Join-Path $PSScriptRoot 'examples/python/package.ps1')
    if ($LASTEXITCODE) { throw 'Python package failed' }

    $target = (cargo metadata $locked $offline --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $packer = Join-Path $target 'release/plugin-pack.exe'
    if (-not $SigningKey) {
        if ($env:RUSTCOM_PACKAGE_KEY) {
            $SigningKey = $env:RUSTCOM_PACKAGE_KEY
        } else {
            $SigningKey = Join-Path $target 'release/signing/dev-ed25519.pk8'
        }
    }
    if (-not (Test-Path -LiteralPath $SigningKey -PathType Leaf)) {
        throw "Signing key not found: $SigningKey. Keep the publisher key outside source control, or set RUSTCOM_PACKAGE_KEY."
    }
    $packages = Join-Path $target 'release/packages'
    New-Item -ItemType Directory -Path $packages -Force | Out-Null
    if (-not $UpdateSigningKey) { $UpdateSigningKey = $SigningKey }
    $metadata = cargo metadata $locked $offline --no-deps --format-version 1 | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object { $_.name -eq 'rustcom' }).version
    & $packer feed rustcom $version $UpdateUrl (Join-Path $target 'release/rustcom.exe') $UpdateSigningKey (Join-Path $target 'release/latest.json')
    if ($LASTEXITCODE) { throw 'Update feed signing failed' }
    foreach ($name in 'crc16', 'xmodem', 'python-echo') {
        $plugin = Join-Path $target "release/plugins/$name"
        $output = Join-Path $packages "$name.rcom-plugin"
        & $packer pack $plugin $SigningKey $output
        if ($LASTEXITCODE) { throw "Offline package failed: $name" }
    }
    Get-Item (Join-Path $target 'release/rustcom.exe'), (Join-Path $target 'release/plugin-pack.exe') |
        Select-Object FullName, Length, LastWriteTime
    Get-ChildItem -LiteralPath (Join-Path $target 'release/plugins') -Directory |
        ForEach-Object { Get-ChildItem -LiteralPath $_.FullName -File } |
        Select-Object FullName, Length, LastWriteTime
    Get-ChildItem -LiteralPath $packages -Filter '*.rcom-plugin' -File |
        Select-Object FullName, Length, LastWriteTime
} finally {
    Pop-Location
}
