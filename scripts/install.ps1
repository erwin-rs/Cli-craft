# Requires only built-in Windows PowerShell (Windows 10/11). No Rust, Git, Node, or Python needed.
# Run inside an extracted Cli-craft Windows release directory with SHA256SUMS.
[CmdletBinding()]
param(
    [string]$BinDir = "",
    [switch]$Local,
    [switch]$Temp,
    [switch]$AddToPath,
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$manifest = Join-Path $PSScriptRoot "SHA256SUMS"

if (-not (Test-Path -LiteralPath $manifest)) {
    throw "SHA256SUMS not found in $PSScriptRoot. Extract the official release archive first."
}

$entries = Get-Content -LiteralPath $manifest | Where-Object { $_.Trim() -ne "" }
foreach ($line in $entries) {
    $parts = $line -split "\s+", 2
    if ($parts.Count -ne 2) { throw "Malformed SHA256SUMS line: $line" }
    $expected = $parts[0].Trim().ToLowerInvariant()
    $file = Join-Path $PSScriptRoot $parts[1].Trim().TrimStart('*')
    if (-not (Test-Path -LiteralPath $file)) { throw "Missing artifact listed in SHA256SUMS: $file" }
    $actual = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "SHA-256 mismatch for ${file}: expected $expected, got $actual"
    }
}

if ([string]::IsNullOrWhiteSpace($BinDir)) {
    if ($Temp) {
        $BinDir = Join-Path $env:TEMP "cli-craft-bin"
    } elseif ($Local) {
        $BinDir = Join-Path (Get-Location).Path ".cli-craft-tools\bin"
    } else {
        $localAppData = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE "AppData\Local" }
        $BinDir = Join-Path $localAppData "cli-craft\bin"
    }
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$bins = @("cli-craft.exe", "cli-craft-runtime.exe")
foreach ($bin in $bins) {
    $source = Join-Path $PSScriptRoot $bin
    if (-not (Test-Path -LiteralPath $source)) { throw "Missing $bin in $PSScriptRoot" }
    $dest = Join-Path $BinDir $bin
    # Running the installer again updates an earlier Cli-craft. Other programs stay untouched.
    if ((Test-Path $dest) -and (-not $Force)) {
        $found = try { (& $dest --version 2>$null) -join " " } catch { "" }
        if ($found -notmatch '^cli-craft ' -and $found -notmatch '"cli-craft-runtime"') {
            throw "$dest is another program. Pass -BinDir <dir> for side-by-side install or -Force to replace it."
        }
    }
}
foreach ($bin in $bins) {
    $source = Join-Path $PSScriptRoot $bin
    $dest = Join-Path $BinDir $bin
    $tmpDest = Join-Path $BinDir ".$([Guid]::NewGuid().ToString('N')).$bin"
    try {
        Copy-Item -LiteralPath $source -Destination $tmpDest -Force
        if ($bin -eq "cli-craft.exe") {
            & $tmpDest --version | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "Smoke test failed for $bin" }
        }
        Move-Item -Path $tmpDest -Destination $dest -Force
    } finally {
        if (Test-Path $tmpDest) { Remove-Item -Path $tmpDest -Force -ErrorAction SilentlyContinue }
    }
}

if ($AddToPath -and (-not $Local) -and (-not $Temp)) {
    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $segments = @()
    if ($userPath) { $segments = $userPath -split ";" | Where-Object { $_ -ne "" } }
    if (-not ($segments | Where-Object { $_.TrimEnd('\') -ieq $BinDir.TrimEnd('\') })) {
        $newPath = if ($userPath) { "$userPath;$BinDir" } else { $BinDir }
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        $env:Path = "$BinDir;$env:Path"
    }
}

$installedExe = Join-Path $BinDir "cli-craft.exe"
Write-Host "Installed Cli-craft (with zero-compiler native runtime) to: $BinDir"
& $installedExe --version
& $installedExe env check --json
