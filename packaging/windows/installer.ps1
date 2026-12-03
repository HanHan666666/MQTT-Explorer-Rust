#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Executable,
    [Parameter(Mandatory)]
    [string] $Version,
    [Parameter(Mandatory)]
    [string] $OutputDirectory,
    [string] $CompilerPath,
    [ValidateNotNullOrEmpty()]
    [string] $Notices
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Windows packaging needs PowerShell on Windows and Inno Setup 6.3 or newer.' }

$number = '(?:0|[1-9][0-9]*)'
$prerelease = "(?:$number|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
$identifier = '[0-9A-Za-z-]+'
$semVer = "\A(?<core>$number\.$number\.$number)(?:-$prerelease(?:\.$prerelease)*)?(?:\+$identifier(?:\.$identifier)*)?\z"
if ($Version -cnotmatch $semVer) { throw 'Version must be a SemVer version, such as 0.1.2 or 0.1.2-alpha.1.' }
$versionCore = $Matches.core

$source = Get-Item -LiteralPath $Executable
if ($source -isnot [System.IO.FileInfo] -or $source.Extension -ine '.exe') {
    throw "Executable must be a Windows .exe file: $Executable"
}
$reader = [System.IO.BinaryReader]::new($source.OpenRead())
try {
    if ($reader.BaseStream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5a4d) {
        throw "Executable is not a Windows PE image: $($source.FullName)"
    }
    $reader.BaseStream.Position = 0x3c
    $peOffset = $reader.ReadInt32()
    if ($peOffset -lt 64 -or $peOffset -gt ($reader.BaseStream.Length - 24)) {
        throw "Executable has an invalid PE header: $($source.FullName)"
    }
    $reader.BaseStream.Position = $peOffset
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw "Executable must be an x64 Windows PE image: $($source.FullName)"
    }
} finally { $reader.Dispose() }

$output = Get-Item -LiteralPath $OutputDirectory
if ($output -isnot [System.IO.DirectoryInfo]) { throw "OutputDirectory must be an existing directory: $OutputDirectory" }
$name = "mqtt-explorer-rust-$Version-windows-x64"
$installer = Join-Path $output.FullName "$name-setup.exe"
$portable = Join-Path $output.FullName "$name.exe"
foreach ($path in @($installer, $portable)) {
    if (Test-Path -LiteralPath $path) { throw "Output already exists; choose a new directory: $path" }
}

if (-not $CompilerPath) {
    $compilerCommand = Get-Command 'ISCC.exe' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($compilerCommand) { $CompilerPath = $compilerCommand.Path }
    else {
        $searchRoots = @($env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramW6432, (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs'))
        $candidates = foreach ($root in $searchRoots) {
            if ($root) {
                Join-Path $root 'Inno Setup 7\ISCC.exe'
                Join-Path $root 'Inno Setup 6\ISCC.exe'
            }
        }
        $CompilerPath = $candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    }
}
if (-not $CompilerPath) { throw 'ISCC.exe was not found. Install Inno Setup 6.3 or newer, or pass -CompilerPath.' }
$compiler = Get-Item -LiteralPath $CompilerPath
if ($compiler -isnot [System.IO.FileInfo] -or $compiler.Name -ine 'ISCC.exe') {
    throw "CompilerPath must point to Inno Setup's ISCC.exe: $CompilerPath"
}

$compilerLicensePath = Join-Path $compiler.DirectoryName 'license.txt'
$compilerLicense = Get-Item -LiteralPath $compilerLicensePath -ErrorAction SilentlyContinue
$includeCompilerLicense = $compilerLicense -is [System.IO.FileInfo] -and $compilerLicense.Length -gt 0
if ($Notices) {
    $noticeFile = Get-Item -LiteralPath $Notices
    if ($noticeFile -isnot [System.IO.FileInfo] -or $noticeFile.Length -eq 0) {
        throw "Notices must point to a nonempty file: $Notices"
    }
    if (-not $includeCompilerLicense) {
        throw "Packaging with -Notices requires the Inno Setup license next to ISCC.exe: $compilerLicensePath"
    }
}

$staging = [System.IO.Directory]::CreateTempSubdirectory('mqtt-explorer-rust-inno-')
try {
    $stagedScript = Join-Path $staging.FullName 'setup.iss'
    $stagedExecutable = Join-Path $staging.FullName 'mqtt-explorer-rust.exe'
    $workspace = Join-Path $PSScriptRoot '../..'
    [System.IO.File]::Copy((Join-Path $PSScriptRoot 'setup.iss'), $stagedScript, $false)
    [System.IO.File]::Copy($source.FullName, $stagedExecutable, $false)
    [System.IO.File]::Copy((Join-Path $source.DirectoryName 'mqtt-explorer-cli.exe'), (Join-Path $staging.FullName 'mqtt-explorer-cli.exe'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'skills/mqtt-explorer/SKILL.md'), (Join-Path $staging.FullName 'SKILL.md'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'apps/desktop/resources/app.ico'), (Join-Path $staging.FullName 'app.ico'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'apps/desktop/resources/ICON-NOTICE.txt'), (Join-Path $staging.FullName 'ICON-NOTICE.txt'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'packaging/EVALUATION.md'), (Join-Path $staging.FullName 'EVALUATION.md'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'docs/UI.md'), (Join-Path $staging.FullName 'USER-GUIDE.md'), $false)
    [System.IO.File]::Copy((Join-Path $workspace 'LICENSE'), (Join-Path $staging.FullName 'LICENSE'), $false)

    $nativeArguments = @('/Qp', "/O$($staging.FullName)", "/DAppVersion=$Version")
    if ($Notices) {
        [System.IO.File]::Copy($noticeFile.FullName, (Join-Path $staging.FullName 'THIRD-PARTY-NOTICES'), $false)
        $nativeArguments += '/DIncludeNotices'
    }
    if ($includeCompilerLicense) {
        [System.IO.File]::Copy($compilerLicense.FullName, (Join-Path $staging.FullName 'INNO-SETUP-LICENSE.txt'), $false)
        $nativeArguments += '/DIncludeCompilerLicense'
    }
    if ($versionCore -match '\A[0-9]{1,5}\.[0-9]{1,5}\.[0-9]{1,5}\z' -and
        -not ($versionCore.Split('.') | Where-Object { [int]$_ -gt [uint16]::MaxValue })) {
        $nativeArguments += "/DAppNumericVersion=$versionCore"
    }
    $nativeArguments += $stagedScript
    & $compiler.FullName @nativeArguments
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne 0) { throw "Inno Setup compilation failed (exit $exitCode). Use Inno Setup 6.3 or newer." }

    [System.IO.File]::Copy((Join-Path $staging.FullName 'mqtt-explorer-rust-setup.exe'), $installer, $false)
    [System.IO.File]::Copy($stagedExecutable, $portable, $false)
} finally {
    $resolved = Get-Item -LiteralPath $staging.FullName
    if ($resolved.FullName -ne $staging.FullName -or $resolved.Attributes.HasFlag([System.IO.FileAttributes]::ReparsePoint)) {
        throw "Refusing to clean an unexpected staging directory: $($staging.FullName)"
    }
    Remove-Item -LiteralPath $resolved.FullName -Recurse -Force
}
Write-Output "Created $installer"
Write-Output "Created $portable"
