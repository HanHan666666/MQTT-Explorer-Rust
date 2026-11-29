#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod windows;

#[cfg(target_os = "macos")]
pub(crate) use macos::lock_running_bundle;
#[cfg(target_os = "macos")]
pub(super) use macos::{PreparedInstall, run_helper};
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) use windows::PreparedInstall;

pub(super) fn package_suffix() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    return Some(macos::SUFFIX);
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    return Some(windows::SUFFIX);
    #[cfg(not(any(
        target_os = "macos",
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    None
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64")
)))]
mod manual {
    use crate::update::release::{UpdateResult, VerifiedDownload};
    use semver::Version;

    pub(in crate::update) struct PreparedInstall(std::convert::Infallible);

    impl PreparedInstall {
        pub(in crate::update) fn prepare(
            downloaded: VerifiedDownload,
            _: &Version,
        ) -> UpdateResult<Self> {
            let VerifiedDownload { directory, path } = downloaded;
            drop((directory, path));
            Err("Install this release using the system's package manager".into())
        }

        pub(in crate::update) fn launch(self) -> UpdateResult<()> {
            match self.0 {}
        }
    }
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64")
)))]
pub(super) use manual::PreparedInstall;
