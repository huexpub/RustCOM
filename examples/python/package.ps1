$ErrorActionPreference = 'Stop'
# Build a standalone python-echo.exe via PyInstaller. RustCOM does not embed
# a Python runtime; optional Python plugins package their own executable.
$target = Join-Path $PSScriptRoot '..\..\target'
$dest = Join-Path $target 'release\plugins\python-echo'
$work = Join-Path ([IO.Path]::GetTempPath()) "rustcom-python-build-$PID"
try {
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    python -B -m PyInstaller --onefile --console --noconfirm --log-level WARN --name python-echo --specpath $work --distpath $dest --workpath $work --paths $PSScriptRoot (Join-Path $PSScriptRoot 'transport.py')
    if ($LASTEXITCODE -ne 0) { throw 'PyInstaller failed' }
    Copy-Item (Join-Path $PSScriptRoot 'plugin.json') $dest -Force
    (Resolve-Path $dest).Path
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
