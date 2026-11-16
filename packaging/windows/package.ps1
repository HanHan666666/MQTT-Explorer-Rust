# Create a new portable archive from an already-built Windows release executable.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string] $OutputZip
)

$ErrorActionPreference = 'Stop'
$workspace = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$executable = Join-Path $workspace 'target/release/desktop.exe'
$guide = Join-Path $workspace 'docs/UI.md'
$readme = Join-Path $PSScriptRoot 'PORTABLE.md'

foreach ($source in @($executable, $guide, $readme)) {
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
$stream = [System.IO.File]::Open($archive, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
try {
    $zip = [System.IO.Compression.ZipArchive]::new($stream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        $items = @(
            @{ Source = $executable; Name = 'desktop.exe' }
            @{ Source = $readme; Name = 'README.md' }
            @{ Source = $guide; Name = 'USER-GUIDE.md' }
        )
        foreach ($item in $items) {
            $entry = $zip.CreateEntry($item.Name, [System.IO.Compression.CompressionLevel]::Optimal)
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
