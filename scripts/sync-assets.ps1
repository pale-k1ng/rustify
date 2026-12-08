# Sync the XPUI bundle into this working tree.
# The bundle is proprietary and gitignored; never commit it.
param(
    [string]$Source = $env:SPOTIFY_XPUI_SRC
)

if (-not $Source) {
    $Source = "C:\Users\Ario\AppData\Local\rea-agents\targets\spotify-xpui"
}
if (-not (Test-Path (Join-Path $Source "index.html"))) {
    throw "XPUI source not found at '$Source'. Set SPOTIFY_XPUI_SRC or pass -Source."
}

$dest = Join-Path $PSScriptRoot "..\assets"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Path (Join-Path $Source "*") -Destination $dest -Recurse -Force
Write-Host "Copied XPUI bundle from '$Source' to '$dest'."
