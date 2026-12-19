# Windows PowerShell 5.1 / PowerShell 7. Run separate phases to isolate credentials.
param(
    [Parameter(Mandatory)] [ValidateSet('Plan','Build','Sign','Publish')] [string]$Phase
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-CheckedCommand([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with $LASTEXITCODE" }
}

function Get-StableVersion([string]$Text) {
    if ($Text -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
        throw "Expected stable major.minor.patch version, got $Text"
    }
    return [version]$Text
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    $repo = $env:GITHUB_REPOSITORY
    if ($repo -notmatch '^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$') { throw 'Missing or invalid GITHUB_REPOSITORY' }
    $publishing = $env:PUBLISH -eq 'true'
    if ($Phase -in 'Sign','Publish' -and !$publishing) { throw 'Publishing is disabled' }
    $key = $env:RUSTCOM_UPDATE_KEY
    if ($publishing -and $key -notmatch '^[a-fA-F0-9]{64}$') { throw 'Set RUSTCOM_UPDATE_KEY to the 64 hex digits of the public key' }
    if (!$key) { Remove-Item Env:RUSTCOM_UPDATE_KEY -ErrorAction SilentlyContinue }
    $expectedFeed = "https://github.com/$repo/releases/latest/download/latest.json"
    if ($env:RUSTCOM_UPDATE_URL -cne $expectedFeed) { throw 'Incorrect RUSTCOM_UPDATE_URL' }
    $exe = 'target/release/rustcom.exe'
    $tool = 'target/release/plugin-pack.exe'
    $feed = 'target/release/latest.json'
    if ($Phase -eq 'Plan') {
        $metadata = (Invoke-CheckedCommand cargo @('metadata','--locked','--no-deps','--format-version','1')) | ConvertFrom-Json
        $version = ($metadata.packages | Where-Object { $_.name -eq 'rustcom' }).version
        if (($metadata.packages | Where-Object { $_.name -eq 'rustcom-ui' }).version -cne $version) { throw 'Desktop and UI versions differ' }
        $current = Get-StableVersion $version
        $resource = Get-Content -Raw apps/desktop/rustcom.rc
        foreach ($field in 'FILEVERSION','PRODUCTVERSION') {
            if ($resource -cnotmatch "(?m)^$field\s+$($version.Replace('.',',')),0\s*$") { throw "Update $field in rustcom.rc to $version" }
        }
        foreach ($field in 'FileVersion','ProductVersion') {
            if (!$resource.Contains(('VALUE "{0}", "{1}\0"' -f $field,$version))) { throw "Update $field in rustcom.rc to $version" }
        }
        $build = 'true'
        if ($publishing) {
            $tags = Invoke-CheckedCommand gh @('api',"repos/$repo/tags?per_page=100",'--paginate','--jq','.[].name')
            foreach ($tagName in $tags) {
                if ($tagName -cmatch '^v([0-9]+\.[0-9]+\.[0-9]+)$' -and (Get-StableVersion $Matches[1]) -ge $current) {
                    Write-Host "Skipping v$version because $tagName already exists."
                    $build = 'false'
                    break
                }
            }
        }
        Add-Content -LiteralPath $env:GITHUB_OUTPUT -Value "build=$build" -Encoding utf8
        Add-Content -LiteralPath $env:GITHUB_ENV -Value "RUSTCOM_RELEASE_VERSION=$version" -Encoding utf8
        Write-Host "RustCOM v$version, publish=$publishing, build=$build"
        return
    }
    $version = $env:RUSTCOM_RELEASE_VERSION
    [void](Get-StableVersion $version)
    $tag = "v$version"
    $url = "https://github.com/$repo/releases/download/$tag/rustcom.exe"
    if ($Phase -eq 'Build') {
        Invoke-CheckedCommand rustc @('-Vv')
        Invoke-CheckedCommand cargo @('test','--locked','--workspace')
        Invoke-CheckedCommand cargo @('build','--locked','--release','-p','rustcom','-p','rustcom-plugin-host','--bin','rustcom','--bin','plugin-pack')
        return
    }
    if ($Phase -eq 'Sign') {
        if (!$env:RUSTCOM_UPDATE_KEY_B64) { throw 'Missing RUSTCOM_UPDATE_KEY_B64 secret' }
        $bytes = [Convert]::FromBase64String($env:RUSTCOM_UPDATE_KEY_B64)
        Remove-Item Env:RUSTCOM_UPDATE_KEY_B64
        $temp = Join-Path $env:RUNNER_TEMP ("rustcom-" + [guid]::NewGuid().ToString('N') + '.pk8')
        try {
            [IO.File]::WriteAllBytes($temp,$bytes)
            $actual = Invoke-CheckedCommand $tool @('public',$temp)
            if ($actual -ne $key) { throw 'Signing secret and compiled update public key do not match' }
            Invoke-CheckedCommand $tool @('feed','rustcom',$version,$url,$exe,$temp,$feed)
        } finally {
            [Array]::Clear($bytes,0,$bytes.Length)
            if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force }
        }
    }
    $manifest = Get-Content -Raw -LiteralPath $feed | ConvertFrom-Json
    if ($manifest.schema -ne 1 -or $manifest.target -cne 'rustcom' -or $manifest.platform -cne 'windows-x86_64' -or
        $manifest.version -cne $version -or $manifest.url -cne $url -or $manifest.signature -cnotmatch '^[a-f0-9]{128}$' -or
        $manifest.size -ne (Get-Item $exe).Length -or $manifest.sha256 -ne (Get-FileHash $exe -Algorithm SHA256).Hash) {
        throw 'Release manifest does not match the Windows executable'
    }
    if ($Phase -eq 'Publish') {
        if ($env:GITHUB_SHA -cnotmatch '^[a-f0-9]{40}$') { throw 'Missing GitHub commit SHA' }
        $head = Invoke-CheckedCommand gh @('api',"repos/$repo/commits/$($env:GITHUB_REF_NAME)",'--jq','.sha')
        if ($head -cne $env:GITHUB_SHA) { throw 'Branch advanced during the build. Publish the newer commit instead.' }
        # A draft keeps the previous latest release live until both assets have uploaded.
        Invoke-CheckedCommand gh @('release','create',$tag,$exe,$feed,'--repo',$repo,'--target',$env:GITHUB_SHA,'--draft','--title',"RustCOM $tag",'--notes',"Windows x64 | SHA-256: $($manifest.sha256)")
        Invoke-CheckedCommand gh @('release','edit',$tag,'--repo',$repo,'--draft=false','--latest')
    }
} finally {
    Pop-Location
}
