use crate::update::release::{UpdateResult, VerifiedDownload};
use semver::Version;
use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Seek},
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_arch = "x86_64")]
pub(in crate::update) const SUFFIX: &str = "macos-x64.dmg";
#[cfg(target_arch = "aarch64")]
pub(in crate::update) const SUFFIX: &str = "macos-arm64.dmg";

const PREFIX: &str = ".mqtt-explorer-update-";
const EXECUTABLE: &str = "mqtt-explorer-rust";
const STAGED: &str = "staged.app";
const HELPER: &str = "update-helper";
const TOOL_TIMEOUT: Duration = Duration::from_secs(45);

pub(in crate::update) struct PreparedInstall {
    directory: tempfile::TempDir,
    installed: PathBuf,
    version: Version,
}

impl PreparedInstall {
    pub(in crate::update) fn prepare(
        package: VerifiedDownload,
        version: &Version,
    ) -> UpdateResult<Self> {
        let executable = fs::canonicalize(std::env::current_exe()?)?;
        let installed = installed_bundle(&executable)?;
        let VerifiedDownload {
            directory, path, ..
        } = package;
        prepare_for(
            &path,
            &executable,
            &installed,
            &Version::parse(env!("CARGO_PKG_VERSION"))?,
            version,
            Some(directory),
        )
    }

    pub(in crate::update) fn launch(self) -> UpdateResult<()> {
        let helper = self.directory.path().join(HELPER);
        Command::new(helper)
            .arg("--apply-staged-update")
            .arg(&self.installed)
            .arg(std::process::id().to_string())
            .arg(self.version.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not start the macOS updater: {error}"))?;
        let _ = self.directory.keep();
        Ok(())
    }
}

fn prepare_for(
    package: &Path,
    executable: &Path,
    installed: &Path,
    current: &Version,
    version: &Version,
    download_directory: Option<tempfile::TempDir>,
) -> UpdateResult<PreparedInstall> {
    validate_bundle(installed, current)?;
    if version.cmp_precedence(current) != std::cmp::Ordering::Greater {
        return Err("The update is not newer than the running application".into());
    }
    let parent = installed
        .parent()
        .ok_or("The application has no parent directory")?;
    let directory = tempfile::Builder::new()
        .prefix(PREFIX)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(|error| format!("Cannot stage an update beside the application: {error}"))?;
    let mount_dir = tempfile::Builder::new()
        .prefix("mqtt-explorer-mount-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let mountpoint = fs::canonicalize(mount_dir.path())?.join("image");
    fs::create_dir(&mountpoint)?;
    let attached = run(
        "/usr/bin/hdiutil",
        &[
            "attach".as_ref(),
            "-readonly".as_ref(),
            "-nobrowse".as_ref(),
            "-noautoopen".as_ref(),
            "-mountpoint".as_ref(),
            mountpoint.as_os_str(),
            package.as_os_str(),
        ],
    );
    let source = mountpoint.join(format!("{}.app", app_core::APP_NAME));
    let result: UpdateResult<()> = attached.and_then(|_| {
        validate_bundle(&source, version)?;
        let staged = directory.path().join(STAGED);
        run("/usr/bin/ditto", &[source.as_os_str(), staged.as_os_str()])?;
        validate_bundle(&staged, version)?;
        fs::copy(executable, directory.path().join(HELPER))?;
        Ok(())
    });
    if let Err(error) = detach_if_mounted(&mountpoint) {
        let retained = mount_dir.keep();
        let retained_download = download_directory.map(tempfile::TempDir::keep);
        return Err(format!(
            "Could not detach the update image; mount retained at {} and download retained at {:?}: {error}",
            retained.display(), retained_download
        )
        .into());
    }
    result?;
    Ok(PreparedInstall {
        directory,
        installed: installed.to_path_buf(),
        version: version.clone(),
    })
}

pub(crate) fn lock_running_bundle() -> io::Result<Option<fs::File>> {
    let executable = fs::canonicalize(std::env::current_exe()?)?;
    if installed_bundle(&executable).is_err() {
        return Ok(None);
    }
    let file = fs::File::open(executable)?;
    file.try_lock_shared().map_err(lock_error)?;
    Ok(Some(file))
}

fn lock_error(error: fs::TryLockError) -> io::Error {
    match error {
        fs::TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "The application bundle is in use",
        ),
        fs::TryLockError::Error(error) => error,
    }
}

fn detach_if_mounted(path: &Path) -> UpdateResult<()> {
    let parent = path
        .parent()
        .ok_or("The update mount has no parent directory")?;
    let device = match path.metadata() {
        Ok(metadata) => metadata.dev(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if device != parent.metadata()?.dev() {
        run("/usr/bin/hdiutil", &["detach".as_ref(), path.as_os_str()])?;
    }
    Ok(())
}

fn installed_bundle(executable: &Path) -> UpdateResult<PathBuf> {
    if executable.file_name().is_none_or(|name| name != EXECUTABLE) {
        return Err("The running executable is not an installed application bundle".into());
    }
    let macos = executable.parent().ok_or("Missing MacOS directory")?;
    let contents = macos.parent().ok_or("Missing Contents directory")?;
    let app = contents.parent().ok_or("Missing application bundle")?;
    if macos.file_name().is_none_or(|name| name != "MacOS")
        || contents.file_name().is_none_or(|name| name != "Contents")
        || app.extension().is_none_or(|extension| extension != "app")
        || app
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Err(
            "Run the installed application from a writable location before updating".into(),
        );
    }
    Ok(app.to_path_buf())
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> UpdateResult<String> {
    let mut output = tempfile::tempfile()?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .spawn()
        .map_err(|error| format!("Could not run {program}: {error}"))?;
    let deadline = Instant::now() + TOOL_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            return Err(format!("Timed out running {program}").into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(4096).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    if !status.success() {
        return Err(format!("{program} failed ({status}): {}", text.trim()).into());
    }
    Ok(text.trim().to_owned())
}

fn validate_bundle(app: &Path, version: &Version) -> UpdateResult<()> {
    if !fs::symlink_metadata(app)?.file_type().is_dir() {
        return Err("The update does not contain a regular application bundle".into());
    }
    let executable = app.join("Contents/MacOS").join(EXECUTABLE);
    if !fs::symlink_metadata(&executable)?.file_type().is_file()
        || fs::canonicalize(&executable)? != executable
    {
        return Err("The application executable is missing or is a symlink".into());
    }
    let plist = app.join("Contents/Info.plist");
    if !fs::symlink_metadata(&plist)?.file_type().is_file() || fs::canonicalize(&plist)? != plist {
        return Err("The application metadata is missing or is a symlink".into());
    }
    let extract = |key: &str| {
        run(
            "/usr/bin/plutil",
            &[
                "-extract".as_ref(),
                key.as_ref(),
                "raw".as_ref(),
                "-o".as_ref(),
                "-".as_ref(),
                plist.as_os_str(),
            ],
        )
    };
    let bundle_version = format!("{}.{}.{}", version.major, version.minor, version.patch);
    if extract("CFBundleIdentifier")? != crate::APP_ID
        || extract("CFBundleExecutable")? != EXECUTABLE
        || extract("CFBundlePackageType")? != "APPL"
        || extract("CFBundleShortVersionString")? != bundle_version
    {
        return Err("The application bundle identity or version does not match the update".into());
    }
    let arch = if cfg!(target_arch = "aarch64") {
        0x0100_000c_u32
    } else {
        0x0100_0007_u32
    };
    let mut header = [0_u8; 16];
    fs::File::open(&executable)?.read_exact(&mut header)?;
    if header[..4] != [0xcf, 0xfa, 0xed, 0xfe]
        || u32::from_le_bytes([header[4], header[5], header[6], header[7]]) != arch
        || u32::from_le_bytes([header[12], header[13], header[14], header[15]]) != 2
    {
        return Err("The application has the wrong architecture".into());
    }
    run(
        "/usr/bin/codesign",
        &["--verify".as_ref(), "--strict".as_ref(), app.as_os_str()],
    )?;
    Ok(())
}

pub(in crate::update) fn run_helper(mut args: impl Iterator<Item = OsString>) -> UpdateResult<()> {
    let installed = PathBuf::from(args.next().ok_or("Missing installed application path")?);
    let pid: i32 = args
        .next()
        .ok_or("Missing application process ID")?
        .into_string()
        .map_err(|_| "Invalid process ID")?
        .parse()?;
    let version = Version::parse(
        &args
            .next()
            .ok_or("Missing update version")?
            .into_string()
            .map_err(|_| "Invalid update version")?,
    )?;
    if args.next().is_some() || pid <= 1 {
        return Err("Invalid update helper arguments".into());
    }
    let helper = fs::canonicalize(std::env::current_exe()?)?;
    let directory = helper.parent().ok_or("Missing helper directory")?;
    let parent = installed.parent().ok_or("Missing application directory")?;
    if helper.file_name().is_none_or(|name| name != HELPER)
        || directory.parent() != Some(parent)
        || !directory
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(PREFIX))
        || fs::canonicalize(parent)? != parent
    {
        return Err("Invalid update helper location".into());
    }
    validate_directory(directory)?;
    let result = (|| -> UpdateResult<()> {
        let pid = rustix::process::Pid::from_raw(pid).ok_or("Invalid process ID")?;
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            match rustix::process::test_kill_process(pid) {
                Err(rustix::io::Errno::SRCH) => break,
                Err(error) => {
                    return Err(format!("Could not check application process: {error}").into());
                }
                Ok(()) if Instant::now() >= deadline => {
                    return Err("Timed out waiting for the application to quit".into());
                }
                Ok(()) => thread::sleep(Duration::from_millis(200)),
            }
        }
        apply_staged(
            &installed,
            directory,
            &Version::parse(env!("CARGO_PKG_VERSION"))?,
            &version,
        )
    })();
    match (result, cleanup(directory)) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(error)) => {
            tracing::warn!(%error, "The update was installed but temporary files could not be removed");
            let _ = Command::new("/usr/bin/osascript")
                .arg("-e")
                .arg(r#"display alert "Update installed" message "The update was installed, but its temporary files could not be removed." as warning"#)
                .status();
            Ok(())
        }
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(cleanup_error)) => {
            Err(format!("{error}; could not clean up the update: {cleanup_error}").into())
        }
    }
}

fn apply_staged(
    installed: &Path,
    directory: &Path,
    current: &Version,
    version: &Version,
) -> UpdateResult<()> {
    if version.cmp_precedence(current) != std::cmp::Ordering::Greater {
        return Err("The staged version is not newer than the installed application".into());
    }
    installed_bundle(&installed.join("Contents/MacOS").join(EXECUTABLE))?;
    validate_directory(directory)?;
    let running = fs::File::open(installed.join("Contents/MacOS").join(EXECUTABLE))?;
    running.try_lock().map_err(lock_error)?;
    validate_bundle(installed, current)?;
    let staged = directory.join(STAGED);
    validate_bundle(&staged, version)?;
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        installed,
        rustix::fs::CWD,
        &staged,
        rustix::fs::RenameFlags::EXCHANGE,
    )
    .map_err(|error| format!("Could not replace the application: {error}"))?;
    Ok(())
}

fn validate_directory(directory: &Path) -> UpdateResult<()> {
    let mut names = fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    if names != [OsString::from(STAGED), OsString::from(HELPER)]
        || !fs::symlink_metadata(directory.join(HELPER))?
            .file_type()
            .is_file()
        || !fs::symlink_metadata(directory.join(STAGED))?
            .file_type()
            .is_dir()
    {
        return Err("The update staging directory contains unexpected files".into());
    }
    Ok(())
}

fn cleanup(directory: &Path) -> UpdateResult<()> {
    validate_directory(directory)?;
    fs::remove_dir_all(directory.join(STAGED))?;
    fs::remove_file(directory.join(HELPER))?;
    fs::remove_dir(directory)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_path_accepts_renamed_app_and_rejects_translocation() {
        let renamed = Path::new("/Applications/Renamed.app/Contents/MacOS/mqtt-explorer-rust");
        assert_eq!(
            installed_bundle(renamed).ok().as_deref(),
            Some(Path::new("/Applications/Renamed.app"))
        );
        for invalid in [
            "/Applications/Renamed.app/Contents/MacOS/other",
            "/Applications/Renamed/Contents/MacOS/mqtt-explorer-rust",
            "/private/AppTranslocation/Renamed.app/Contents/MacOS/mqtt-explorer-rust",
        ] {
            assert!(installed_bundle(Path::new(invalid)).is_err(), "{invalid}");
        }
    }

    fn synthetic_bundle(app: &Path, version: &Version) -> UpdateResult<()> {
        let contents = app.join("Contents");
        fs::create_dir_all(contents.join("MacOS"))?;
        fs::copy(
            std::env::current_exe()?,
            contents.join("MacOS").join(EXECUTABLE),
        )?;
        fs::write(
            contents.join("Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{}</string>
<key>CFBundleExecutable</key><string>{}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{}</string>
<key>CFBundleVersion</key><string>{}</string>
</dict></plist>"#,
                crate::APP_ID,
                EXECUTABLE,
                version,
                version
            ),
        )?;
        run(
            "/usr/bin/codesign",
            &[
                "--force".as_ref(),
                "--sign".as_ref(),
                "-".as_ref(),
                app.as_os_str(),
            ],
        )?;
        Ok(())
    }

    #[test]
    fn stages_and_exchanges_scratch_dmg() -> UpdateResult<()> {
        let temp = tempfile::tempdir()?;
        let root = fs::canonicalize(temp.path())?;
        let current = Version::new(1, 0, 0);
        let next = Version::new(2, 0, 0);
        let installed = root.join("Renamed.app");
        synthetic_bundle(&installed, &current)?;
        let source_dir = root.join("image-source");
        fs::create_dir(&source_dir)?;
        synthetic_bundle(
            &source_dir.join(format!("{}.app", app_core::APP_NAME)),
            &next,
        )?;
        let image = root.join("update.dmg");
        run(
            "/usr/bin/hdiutil",
            &[
                "create".as_ref(),
                "-srcfolder".as_ref(),
                source_dir.as_os_str(),
                "-format".as_ref(),
                "UDZO".as_ref(),
                image.as_os_str(),
            ],
        )?;
        let executable = installed.join("Contents/MacOS").join(EXECUTABLE);
        assert!(
            prepare_for(
                &image,
                &executable,
                &installed,
                &current,
                &Version::new(3, 0, 0),
                None,
            )
            .is_err()
        );
        validate_bundle(&installed, &current)?;
        let prepared = prepare_for(&image, &executable, &installed, &current, &next, None)?;
        assert!(
            apply_staged(
                &installed,
                prepared.directory.path(),
                &Version::new(0, 9, 0),
                &next
            )
            .is_err()
        );
        validate_bundle(&installed, &current)?;
        let running = fs::File::open(&executable)?;
        running.try_lock_shared().map_err(lock_error)?;
        assert!(apply_staged(&installed, prepared.directory.path(), &current, &next).is_err());
        validate_bundle(&installed, &current)?;
        drop(running);
        apply_staged(&installed, prepared.directory.path(), &current, &next)?;
        validate_bundle(&installed, &next)?;
        validate_bundle(&prepared.directory.path().join(STAGED), &current)?;
        Ok(())
    }
}
