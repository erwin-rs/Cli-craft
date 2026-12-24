# Zero-install Windows bootstrapper for Cli-craft (Windows 10/11 built-in PowerShell only).
# Downloads precompiled cli-craft.exe + cli-craft-runtime.exe from GitHub Releases and verifies SHA-256.
# Examples:
#   Global user install:   .\get-cli-craft.ps1 -AddToPath
#   Project-local install: .\get-cli-craft.ps1 -Local
#   Temporary install:     .\get-cli-craft.ps1 -Temp
[CmdletBinding()]
param(
    [string]$Version = "latest",
    [string]$BinDir = "",
    [switch]$Local,
    [switch]$Temp,
    [switch]$AddToPath,
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$Repo = "erwin-rs/Cli-craft"
$Headers = @{ "User-Agent" = "cli-craft-bootstrap" }

if ($Version -eq "latest") {
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $Headers
    $tag = $release.tag_name
} else {
    $tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$tag" -Headers $Headers
}

$asset = $release.assets | Where-Object { $_.name -like "*windows-x86_64-r2.zip" } | Select-Object -First 1
if ($asset) {
    $sumsName = "SHA256SUMS-windows-r2"
} else {
    $sumsName = "SHA256SUMS"
    $asset = $release.assets | Where-Object { $_.name -like "*windows-x86_64.zip" } | Select-Object -First 1
}
if (-not $asset) {
    throw "No Windows x86_64 release archive found in $Repo release $tag."
}

# Older bundled installers change to their extraction directory.
if ($BinDir) {
    $BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
} elseif ($Local -and -not $Temp) {
    $BinDir = Join-Path (Get-Location).Path ".cli-craft-tools\bin"
}

$work = Join-Path $env:TEMP "cli-craft-dl-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
    $zipPath = Join-Path $work $asset.name
    Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $zipPath -Headers $Headers

    $sumsAsset = $release.assets | Where-Object { $_.name -eq $sumsName } | Select-Object -First 1
    if (-not $sumsAsset) { throw "Missing $sumsName in release $tag" }
    $sumsPath = Join-Path $work "RELEASE_SHA256SUMS"
    Invoke-WebRequest -UseBasicParsing -Uri $sumsAsset.browser_download_url -OutFile $sumsPath -Headers $Headers
    $pattern = '^([a-fA-F0-9]{64})\s+\*?' + [regex]::Escape($asset.name) + '$'
    $checksums = @(Get-Content $sumsPath | Where-Object { $_ -match $pattern })
    if ($checksums.Count -ne 1) { throw "Expected one checksum for $($asset.name)" }
    $expected = $checksums[0].Substring(0, 64)
    if ((Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash -ne $expected) {
        throw "Release archive SHA-256 mismatch for $($asset.name)"
    }

    $extractDir = Join-Path $work "extracted"
    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

    $installer = Get-ChildItem -Path $extractDir -Recurse -Filter "install.ps1" | Select-Object -First 1
    if ($installer) {
        $params = @{}
        if ($BinDir) { $params["BinDir"] = $BinDir }
        if ($Local) { $params["Local"] = $true }
        if ($Temp) { $params["Temp"] = $true }
        if ($AddToPath) { $params["AddToPath"] = $true }
        if ($Force) { $params["Force"] = $true }
        Push-Location
        try { & $installer.FullName @params } finally { Pop-Location }
    } else {
        # Fallback for archives without bundled install.ps1
        if ([string]::IsNullOrWhiteSpace($BinDir)) {
            $BinDir = if ($Temp) { Join-Path $env:TEMP "cli-craft-bin" }
                      elseif ($Local) { Join-Path (Get-Location).Path ".cli-craft-tools\bin" }
                      else { Join-Path $env:LOCALAPPDATA "cli-craft\bin" }
        }
        New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
        Get-ChildItem -Path $extractDir -Recurse -Filter "cli-craft*.exe" | ForEach-Object {
            Copy-Item -Path $_.FullName -Destination (Join-Path $BinDir $_.Name) -Force:$Force
        }
        & (Join-Path $BinDir "cli-craft.exe") --version
    }
} finally {
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
}
