[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Destination
)

$ErrorActionPreference = 'Stop'

# This is the same release-hosted map pack used by .github/workflows/build-native.yml.
$mapPackUrl = 'https://github.com/zadzanl/Project-Reality-Mortar-Calculator/releases/download/maps-v1.9.0.1/pr-maps-pack.zip'
$tempZip = Join-Path ([System.IO.Path]::GetTempPath()) "pr-maps-pack-$([guid]::NewGuid()).zip"
$tempExtract = Join-Path ([System.IO.Path]::GetTempPath()) "pr-maps-pack-$([guid]::NewGuid())"

try {
    Write-Host 'Downloading the official processed map pack (about 93 MB)...'
    Invoke-WebRequest -Uri $mapPackUrl -OutFile $tempZip
    Expand-Archive -LiteralPath $tempZip -DestinationPath $tempExtract

    $source = Join-Path $tempExtract 'packed_maps'
    $manifest = Join-Path $source 'manifest.json'
    $archives = @(Get-ChildItem $source -Filter '*.prmap' -File -ErrorAction Stop)
    if (-not (Test-Path $manifest) -or $archives.Count -eq 0) {
        throw 'The downloaded map pack did not contain manifest.json and .prmap files.'
    }

    New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    Copy-Item -Path (Join-Path $source '*.prmap') -Destination $Destination -Force
    Copy-Item -LiteralPath $manifest -Destination (Join-Path $Destination 'manifest.json') -Force

    $dsmFiles = @(Get-ChildItem $source -Filter '*.prdsm' -File -ErrorAction SilentlyContinue)
    if ($dsmFiles.Count -gt 0) {
        Copy-Item -Path (Join-Path $source '*.prdsm') -Destination $Destination -Force
    }

    $roadFiles = @(Get-ChildItem $source -Filter '*.prroad' -File -ErrorAction SilentlyContinue)
    if ($roadFiles.Count -gt 0) {
        Copy-Item -Path (Join-Path $source '*.prroad') -Destination $Destination -Force
    }

    $summary = "Installed $($archives.Count) processed map archives"
    $optional = @()
    if ($dsmFiles.Count -gt 0) { $optional += "$($dsmFiles.Count) .prdsm" }
    if ($roadFiles.Count -gt 0) { $optional += "$($roadFiles.Count) .prroad" }
    if ($optional.Count -gt 0) {
        $summary += " ($($optional -join ', ') sidecars)"
    }
    Write-Host "$summary."
}
finally {
    Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $tempExtract -Recurse -Force -ErrorAction SilentlyContinue
}
