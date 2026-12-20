# Windows PowerShell 5.1 / PowerShell 7. Run separate phases to isolate credentials.
param(
    [Parameter(Mandatory)] [ValidateSet('Plan','Build','Publish')] [string]$Phase
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-CheckedCommand([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with $LASTEXITCODE" }
}

function Get-GhLines([string[]]$Arguments) {
    $lines = & gh @Arguments
    if ($LASTEXITCODE -ne 0) { throw "gh exited with $LASTEXITCODE" }
    return @($lines | ForEach-Object { "$_".Trim() } | Where-Object { $_ })
}

function ConvertTo-ReleaseTag([string]$Text) {
    if ($Text -cnotmatch '^[0-9]{2}\.(0[1-9]|1[0-2])\.(0[1-9]|[12][0-9]|3[01])\.[0-9]{2}$') {
        throw "Release tag must use YY.MM.DD.HH format (example 26.12.20.11), got $Text"
    }
    return [version]::Parse($Text)
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    $repo = $env:GITHUB_REPOSITORY
    if ($repo -notmatch '^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$') { throw 'Missing or invalid GITHUB_REPOSITORY' }
    $exe = 'target/release/rustcom.exe'
    if ($Phase -eq 'Plan') {
        $known = @{}
        $max = $null
        foreach ($raw in @(Get-GhLines @('api', "repos/$repo/tags?per_page=100", '--paginate', '--jq', '.[].name'))) {
            $existing = $raw.Trim()
            try { $parsed = ConvertTo-ReleaseTag $existing } catch { continue }
            $known[$existing] = $true
            if ($null -eq $max -or $parsed -gt $max) { $max = $parsed }
        }
        $zone = [TimeZoneInfo]::FindSystemTimeZoneById('China Standard Time')
        $now = [TimeZoneInfo]::ConvertTimeFromUtc([DateTime]::UtcNow, $zone)
        $invariant = [Globalization.CultureInfo]::InvariantCulture
        $prefix = $now.ToString('yy.MM.dd', $invariant)
        $last = [int]$now.Hour
        while ($true) {
            if ($last -gt 99) { throw 'No free release tag remains for today' }
            $candidate = "$prefix.$($last.ToString('00', $invariant))"
            $parsed = [version]::Parse($candidate)
            if (!$known.ContainsKey($candidate) -and ($null -eq $max -or $parsed -gt $max)) { break }
            $last++
        }
        $tag = $candidate
        Add-Content -LiteralPath $env:GITHUB_OUTPUT -Value "tag=$tag" -Encoding utf8
        Write-Host "Release tag: $tag"
        return
    }

    $tag = $env:RUSTCOM_RELEASE_TAG
    [void](ConvertTo-ReleaseTag $tag)
    if ($Phase -eq 'Build') {
        if ($env:RUSTCOM_BUILD_VERSION -cne $tag) { throw 'RUSTCOM_BUILD_VERSION must match the release tag' }
        $expectedApi = "https://api.github.com/repos/$repo/releases/latest"
        if ($env:RUSTCOM_RELEASE_API_URL -cne $expectedApi) { throw 'Incorrect RUSTCOM_RELEASE_API_URL' }
        Invoke-CheckedCommand rustc @('-Vv')
        Invoke-CheckedCommand cargo @('test', '--locked', '--workspace')
        Invoke-CheckedCommand cargo @('build', '--locked', '--release', '-p', 'rustcom', '--bin', 'rustcom')
        return
    }

    if ($env:GITHUB_SHA -cnotmatch '^[a-f0-9]{40}$') { throw 'Missing GitHub commit SHA' }
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Missing release executable' }
    $size = (Get-Item -LiteralPath $exe).Length
    if ($size -le 0 -or $size -gt 256MB) { throw 'Release executable is empty or larger than 256 MiB' }
    $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "Publishing $tag ($size bytes, SHA-256 $hash)"
    Invoke-CheckedCommand gh @(
        'release', 'create', $tag, $exe, '--repo', $repo, '--target', $env:GITHUB_SHA,
        '--title', "RustCOM $tag", '--notes', "RustCOM $tag | Windows x64 | SHA-256: $hash", '--latest'
    )
} finally {
    Pop-Location
}
