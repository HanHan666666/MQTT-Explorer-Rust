#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Installer,
    [Parameter(Mandatory)]
    [string] $Portable,
    [ValidateNotNullOrEmpty()]
    [string] $Notices,
    [switch] $DisposableUser
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or -not [Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell on Windows.' }
if (-not $DisposableUser) { throw 'Run only in a disposable Windows account or VM. Pass -DisposableUser to confirm.' }

$installerFile = Get-Item -LiteralPath $Installer
$portableFile = Get-Item -LiteralPath $Portable
foreach ($file in @($installerFile, $portableFile)) {
    if ($file -isnot [System.IO.FileInfo] -or $file.Extension -ine '.exe') {
        throw "Expected a Windows executable file: $($file.FullName)"
    }
}
& (Join-Path $PSScriptRoot 'verify-icons.ps1') -Installer $installerFile.FullName -Portable $portableFile.FullName `
    -Icon (Join-Path $PSScriptRoot '../../apps/desktop/resources/app.ico')

$roaming = [Environment]::GetFolderPath('ApplicationData')
$local = [Environment]::GetFolderPath('LocalApplicationData')
if (-not $roaming -or -not $local) { throw 'The disposable account must have a loaded Windows user profile.' }
$projectName = 'mqtt-explorer-rust\MQTT Explorer Rust'
$roamingProject = Join-Path $roaming $projectName
$localProject = Join-Path $local $projectName
$installDir = Join-Path $local 'Programs\MQTT Explorer Rust'
$installedExecutable = Join-Path $installDir 'mqtt-explorer-rust.exe'
$installedCli = Join-Path $installDir 'mqtt-explorer-cli.exe'
$docDir = Join-Path $installDir 'docs'
$docNames = @('EVALUATION.md', 'USER-GUIDE.md', 'LICENSE', 'ICON-NOTICE.txt')
$docHashes = @{ LICENSE = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot '../../LICENSE') -Algorithm SHA256).Hash }
$docHashes['ICON-NOTICE.txt'] = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot '../../apps/desktop/resources/ICON-NOTICE.txt') -Algorithm SHA256).Hash
if ($Notices) {
    $noticeFile = Get-Item -LiteralPath $Notices
    if ($noticeFile -isnot [System.IO.FileInfo] -or $noticeFile.Length -eq 0) {
        throw "Notices must point to a nonempty file: $Notices"
    }
    $docNames += @('THIRD-PARTY-NOTICES', 'INNO-SETUP-LICENSE.txt')
    $docHashes['THIRD-PARTY-NOTICES'] = (Get-FileHash -LiteralPath $noticeFile.FullName -Algorithm SHA256).Hash
}
$uninstaller = Join-Path $installDir 'unins000.exe'
$entry = 'io.github.hanhan666666.MQTTExplorerRust_is1'
$currentUserKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$entry"
$machineKey = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$entry"
$machine32Key = "HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\$entry"
$installParent = Split-Path -Parent $installDir
foreach ($parent in @((Split-Path -Parent $roamingProject), (Split-Path -Parent $localProject), $installParent)) {
    if ((Test-Path -LiteralPath $parent) -and (Get-Item -LiteralPath $parent -Force).Attributes.HasFlag([System.IO.FileAttributes]::ReparsePoint)) {
        throw "Refusing to use a redirected application directory: $parent"
    }
}
foreach ($path in @($roamingProject, $localProject, $installDir, $currentUserKey, $machineKey, $machine32Key)) {
    if (Test-Path -LiteralPath $path) { throw "Refusing to use an existing app profile or installation: $path" }
}

$scratch = [System.IO.Directory]::CreateTempSubdirectory('mqtt-installer-smoke-').FullName
$installLog = Join-Path $scratch 'install.log'
$uninstallLog = Join-Path $scratch 'uninstall.log'
$smokeData = Join-Path $scratch 'startup data'
$profileData = [System.IO.Directory]::CreateDirectory((Join-Path $roamingProject 'data'))
$sentinel = Join-Path $profileData.FullName 'packaging-smoke-sentinel.txt'
$sentinelText = 'Do not delete application data.'
Set-Content -LiteralPath $sentinel -Value $sentinelText -NoNewline

$silent = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
$installArguments = $silent + @('/SP-', '/NOICONS', '/TASKS=', ('/LOG="{0}"' -f $installLog))
$uninstallArguments = $silent + @('/LOG="{0}"' -f $uninstallLog)
try {
    $setup = Start-Process -FilePath $installerFile.FullName -ArgumentList $installArguments -WindowStyle Hidden -Wait -PassThru
    if ($setup.ExitCode -ne 0) { throw "Silent setup failed (exit $($setup.ExitCode)). See $installLog" }
    if (-not (Test-Path -LiteralPath $currentUserKey) -or (Test-Path -LiteralPath $machineKey) -or (Test-Path -LiteralPath $machine32Key)) {
        throw "Setup did not register a current-user installation only. See $installLog"
    }
    if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf)) { throw "Setup did not create an uninstaller. See $installLog" }
    if ((Get-FileHash -LiteralPath $installedExecutable -Algorithm SHA256).Hash -ne
        (Get-FileHash -LiteralPath $portableFile.FullName -Algorithm SHA256).Hash) {
        throw 'Installed executable does not match the portable release executable.'
    }
    foreach ($name in $docNames) {
        $path = Join-Path $docDir $name
        $doc = Get-Item -LiteralPath $path -ErrorAction SilentlyContinue
        if ($doc -isnot [System.IO.FileInfo] -or $doc.Length -eq 0) { throw "Missing or empty installed document: $path" }
        if ($docHashes.ContainsKey($name) -and (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $docHashes[$name]) {
            throw "Installed document does not match its source: $path"
        }
    }

    if (-not (Test-Path -LiteralPath (Join-Path $docDir 'SKILL.md') -PathType Leaf)) { throw 'Missing installed SKILL.md' }
    $cliOutput = & $installedCli --data-dir $smokeData context --json
    if ($LASTEXITCODE -ne 1 -or ($cliOutput | ConvertFrom-Json).error.code -ne 'AGENT_DISABLED') {
        throw 'Installed CLI did not return the expected piped JSON response.'
    }
    $startInfo = [System.Diagnostics.ProcessStartInfo]::new($installedExecutable)
    $startInfo.UseShellExecute = $false
    foreach ($argument in @('--smoke-test', '--data-dir', $smokeData)) { $startInfo.ArgumentList.Add($argument) }
    $desktop = [System.Diagnostics.Process]::Start($startInfo)
    try {
        if (-not $desktop.WaitForExit(30000)) {
            $desktop.Kill()
            $desktop.WaitForExit()
            throw 'Installed desktop did not exit within 30 seconds in smoke mode.'
        }
        if ($desktop.ExitCode -ne 0) { throw "Installed desktop startup smoke failed (exit $($desktop.ExitCode))." }
        if (-not (Test-Path -LiteralPath (Join-Path $smokeData 'config.sqlite') -PathType Leaf)) {
            throw 'Installed desktop did not initialize its isolated smoke data.'
        }
    } finally { $desktop.Dispose() }
} finally {
    if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
        $uninstall = Start-Process -FilePath $uninstaller -ArgumentList $uninstallArguments -WindowStyle Hidden -Wait -PassThru
        if ($uninstall.ExitCode -ne 0) { throw "Silent uninstall failed (exit $($uninstall.ExitCode)). See $uninstallLog" }
    }
}

$installedDocs = $docNames | ForEach-Object { Join-Path $docDir $_ }
foreach ($path in @($installedExecutable, $installedCli, (Join-Path $docDir 'SKILL.md'), $currentUserKey) + $installedDocs) {
    if (Test-Path -LiteralPath $path) { throw "Uninstall did not remove $path. See $uninstallLog" }
}
if (-not (Test-Path -LiteralPath $sentinel -PathType Leaf) -or (Get-Content -LiteralPath $sentinel -Raw) -cne $sentinelText) {
    throw "Uninstall did not preserve the disposable profile data. See $uninstallLog"
}
if (-not (Test-Path -LiteralPath (Join-Path $smokeData 'config.sqlite') -PathType Leaf)) {
    throw "Uninstall removed the isolated startup data. See $uninstallLog"
}
Write-Output "Verified per-user install, installed executable, startup and uninstall; disposable data and logs retained at $roamingProject and $scratch."
exit 0
