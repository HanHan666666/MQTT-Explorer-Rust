use crate::update::release::{UpdateResult, VerifiedDownload};
use semver::Version;
use std::{
    cmp::Ordering,
    ffi::OsString,
    io,
    os::windows::process::CommandExt as _,
    path::PathBuf,
    process::{Command, Stdio},
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

pub(in crate::update) const SUFFIX: &str = "windows-x64-setup.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(in crate::update) struct PreparedInstall {
    download: VerifiedDownload,
    version: Version,
    powershell: PathBuf,
}

impl PreparedInstall {
    pub(in crate::update) fn prepare(
        download: VerifiedDownload,
        version: &Version,
    ) -> UpdateResult<Self> {
        check_installed_version(version)?;
        Ok(Self {
            download,
            version: version.clone(),
            powershell: windows_powershell()?,
        })
    }

    pub(in crate::update) fn launch(self) -> UpdateResult<()> {
        check_installed_version(&self.version)?;
        let digest = self
            .download
            .sha256
            .map(|byte| format!("{byte:02x}"))
            .concat();
        Command::new(&self.powershell)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("windows-install.ps1"),
            ])
            .env("MQTT_EXPLORER_UPDATE_PID", std::process::id().to_string())
            .env("MQTT_EXPLORER_UPDATE_SETUP", &self.download.path)
            .env("MQTT_EXPLORER_UPDATE_SHA256", digest)
            .env_remove("PSModulePath")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not start the Windows updater: {error}"))?;
        drop(self.download.directory.keep());
        Ok(())
    }
}

fn windows_powershell() -> UpdateResult<PathBuf> {
    let path = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|key| key.get_value::<OsString, _>("SystemRoot"))
        .map_err(|error| format!("Could not locate the Windows system directory: {error}"))?;
    let path = PathBuf::from(path).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !path.is_absolute() || !path.is_file() {
        return Err("Windows PowerShell was not found in the system directory".into());
    }
    Ok(path)
}

fn check_installed_version(version: &Version) -> UpdateResult<()> {
    let key = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}_is1",
        crate::APP_ID
    );
    let registry = match RegKey::predef(HKEY_CURRENT_USER).open_subkey(key) {
        Ok(registry) => registry,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(
                format!("Could not check the per-user Windows installation: {error}").into(),
            );
        }
    };
    let installed = registry
        .get_value::<String, _>("DisplayVersion")
        .map_err(|error| format!("Could not read the installed Windows version: {error}"))?;
    require_newer(&installed, version)
}

fn require_newer(installed: &str, version: &Version) -> UpdateResult<()> {
    let installed = Version::parse(installed)
        .map_err(|_| "The installed Windows version is not a valid semantic version")?;
    if installed.cmp_precedence(version) != Ordering::Less {
        return Err(
            format!("Version {installed} is already installed for this Windows account").into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_updater_only_replaces_older_installations() {
        let target = Version::new(1, 10, 0);
        assert!(require_newer("1.9.5", &target).is_ok());
        assert!(require_newer("1.10.0-rc.2", &target).is_ok());
        for blocked in ["1.10.0", "1.10.0+local", "1.11.0", "unrecognized"] {
            assert!(require_newer(blocked, &target).is_err(), "{blocked}");
        }
    }
}
