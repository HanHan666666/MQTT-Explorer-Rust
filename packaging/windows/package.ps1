# Create a new portable archive from an already-built Windows release executable.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string] $OutputZip,
    [string] $Notices
)

$ErrorActionPreference = 'Stop'
$workspace = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$executable = Join-Path $workspace 'target/release/mqtt-explorer-rust.exe'
$cli = Join-Path $workspace 'target/release/mqtt-explorer-cli.exe'
$skill = Join-Path $workspace 'skills/mqtt-explorer/SKILL.md'
$guide = Join-Path $workspace 'docs/UI.md'
$readme = Join-Path $PSScriptRoot 'PORTABLE.md'
$iconNotice = Join-Path $workspace 'apps/desktop/resources/ICON-NOTICE.txt'
$license = Join-Path $workspace 'LICENSE'
$sources = @($executable, $cli, $skill, $guide, $readme, $iconNotice, $license)
if ($Notices) { $sources += $Notices }

foreach ($source in $sources) {
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "Required file is missing: $source"
    }
}
$archive = [System.IO.Path]::GetFullPath($OutputZip)
if ([System.IO.Path]::GetExtension($archive) -ine '.zip') {
    throw 'OutputZip must name a .zip file.'
}
if (Test-Path -LiteralPath $archive) {
    throw "Output already exists; choose a new path: $archive"
}
$parent = [System.IO.Path]::GetDirectoryName($archive)
if (-not (Test-Path -LiteralPath $parent -PathType Container)) {
    throw "Output directory does not exist: $parent"
}

# CreateNew prevents an existing destination from being overwritten. Files are
# streamed directly into the archive; no recursive temporary-directory cleanup.
Add-Type -AssemblyName System.IO.Compression
# Spend more time on compression once at packaging time. The ZIP still uses
# standard Deflate, and extraction restores the original executable bytes.
$compression = if ([Enum]::IsDefined([System.IO.Compression.CompressionLevel], 'SmallestSize')) {
    [System.IO.Compression.CompressionLevel]::SmallestSize
} else {
    [System.IO.Compression.CompressionLevel]::Optimal
}
$stream = [System.IO.File]::Open($archive, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
try {
    $zip = [System.IO.Compression.ZipArchive]::new($stream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        $items = @(
            @{ Source = $executable; Name = 'mqtt-explorer-rust.exe' }
            @{ Source = $cli; Name = 'mqtt-explorer-cli.exe' }
            @{ Source = $skill; Name = 'SKILL.md' }
            @{ Source = $readme; Name = 'README.md' }
            @{ Source = $guide; Name = 'USER-GUIDE.md' }
            @{ Source = $iconNotice; Name = 'ICON-NOTICE.txt' }
            @{ Source = $license; Name = 'LICENSE' }
        )
        if ($Notices) { $items += @{ Source = $Notices; Name = 'THIRD-PARTY-NOTICES' } }
        foreach ($item in $items) {
            $entry = $zip.CreateEntry($item.Name, $compression)
            $inputStream = [System.IO.File]::OpenRead($item.Source)
            try {
                $entryStream = $entry.Open()
                try { $inputStream.CopyTo($entryStream) }
                finally { $entryStream.Dispose() }
            } finally { $inputStream.Dispose() }
        }
    } finally { $zip.Dispose() }
} finally { $stream.Dispose() }
Write-Output "Created $archive"
