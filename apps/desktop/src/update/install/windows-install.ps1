$ErrorActionPreference = 'Stop'
$installer = $env:MQTT_EXPLORER_UPDATE_SETUP
$parentId = [int]$env:MQTT_EXPLORER_UPDATE_PID
$sha256 = $env:MQTT_EXPLORER_UPDATE_SHA256
$env:MQTT_EXPLORER_UPDATE_PID = $null
$env:MQTT_EXPLORER_UPDATE_SETUP = $null
$env:MQTT_EXPLORER_UPDATE_SHA256 = $null
$directory = [IO.Path]::GetDirectoryName($installer)
$failure = $null

try {
    try {
        $parent = [Diagnostics.Process]::GetProcessById($parentId)
    } catch [ArgumentException] {
        $parent = $null
    }
    if ($parent) {
        try {
            if (-not $parent.WaitForExit(45000)) {
                throw 'The app did not close within 45 seconds. Close it and retry the update.'
            }
        } finally {
            $parent.Dispose()
        }
    }

    if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ine $sha256) {
        throw 'The downloaded installer has changed. Download the update again.'
    }
    $startInfo = [Diagnostics.ProcessStartInfo]::new($installer)
    $startInfo.UseShellExecute = $false
    $startInfo.WorkingDirectory = [Environment]::SystemDirectory
    $startInfo.Arguments = '/SILENT /NORESTART /NORESTARTAPPLICATIONS /SP- /CURRENTUSER /NOCLOSEAPPLICATIONS'
    $setup = [Diagnostics.Process]::Start($startInfo)
    try {
        $setup.WaitForExit()
        if ($setup.ExitCode -ne 0) {
            throw "Setup stopped with exit code $($setup.ExitCode). You can retry from GitHub Releases."
        }
    } finally {
        $setup.Dispose()
    }
} catch {
    $failure = $_.Exception.Message
} finally {
    try {
        Remove-Item -LiteralPath $installer -Force -ErrorAction Stop
        [IO.Directory]::Delete($directory)
    } catch {
        [Console]::Error.WriteLine($_.Exception.Message)
    }
}

if ($failure) {
    Add-Type -AssemblyName System.Windows.Forms
    [void][Windows.Forms.MessageBox]::Show(
        $failure, 'MQTT Explorer Rust update', 'OK', 'Error'
    )
    exit 1
}
