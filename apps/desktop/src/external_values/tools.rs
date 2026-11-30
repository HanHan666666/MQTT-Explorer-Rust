use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use app_core::config::ExternalDiffPreference;
use ui_gpui::ExternalDiffTool;

struct Tool {
    id: &'static str,
    name: &'static str,
    prefix: &'static [&'static str],
    windows: &'static [&'static str],
    macos: &'static [&'static str],
    linux: &'static [&'static str],
}

impl Tool {
    fn candidates(&self) -> &'static [&'static str] {
        match env::consts::OS {
            "windows" => self.windows,
            "macos" => self.macos,
            "linux" => self.linux,
            _ => &[],
        }
    }
}

const fn jetbrains(
    id: &'static str,
    name: &'static str,
    windows: &'static [&'static str],
    macos: &'static [&'static str],
    linux: &'static [&'static str],
) -> Tool {
    Tool {
        id,
        name,
        prefix: &["diff"],
        windows,
        macos,
        linux,
    }
}

const TOOLS: &[Tool] = &[
    Tool {
        id: "vscode",
        name: "VS Code",
        prefix: &["--diff"],
        windows: &["Code.exe", "Microsoft VS Code/Code.exe"],
        macos: &[
            "code",
            "Visual Studio Code.app/Contents/Resources/app/bin/code",
        ],
        linux: &["code"],
    },
    Tool {
        id: "vscode-insiders",
        name: "VS Code Insiders",
        prefix: &["--diff"],
        windows: &[
            "Code - Insiders.exe",
            "Microsoft VS Code Insiders/Code - Insiders.exe",
        ],
        macos: &[
            "code-insiders",
            "Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders",
        ],
        linux: &["code-insiders"],
    },
    Tool {
        id: "vscodium",
        name: "VSCodium",
        prefix: &["--diff"],
        windows: &["VSCodium.exe", "VSCodium/VSCodium.exe"],
        macos: &["codium", "VSCodium.app/Contents/Resources/app/bin/codium"],
        linux: &["codium"],
    },
    Tool {
        id: "cursor",
        name: "Cursor",
        prefix: &["--diff"],
        windows: &["Cursor.exe", "cursor/Cursor.exe"],
        macos: &["cursor", "Cursor.app/Contents/Resources/app/bin/cursor"],
        linux: &["cursor"],
    },
    Tool {
        id: "zed",
        name: "Zed",
        prefix: &["--diff"],
        windows: &["zed.exe", "Zed/zed.exe"],
        macos: &["zed", "Zed.app/Contents/MacOS/cli"],
        linux: &["zed"],
    },
    jetbrains(
        "idea",
        "IntelliJ IDEA",
        &["idea64.exe", "idea.exe"],
        &[
            "idea",
            "IntelliJ IDEA.app/Contents/MacOS/idea",
            "IntelliJ IDEA CE.app/Contents/MacOS/idea",
        ],
        &["idea", "idea.sh"],
    ),
    jetbrains(
        "pycharm",
        "PyCharm",
        &["pycharm64.exe", "pycharm.exe"],
        &[
            "pycharm",
            "PyCharm.app/Contents/MacOS/pycharm",
            "PyCharm CE.app/Contents/MacOS/pycharm",
        ],
        &["pycharm", "pycharm.sh"],
    ),
    jetbrains(
        "webstorm",
        "WebStorm",
        &["webstorm64.exe", "webstorm.exe"],
        &["webstorm", "WebStorm.app/Contents/MacOS/webstorm"],
        &["webstorm", "webstorm.sh"],
    ),
    jetbrains(
        "goland",
        "GoLand",
        &["goland64.exe", "goland.exe"],
        &["goland", "GoLand.app/Contents/MacOS/goland"],
        &["goland", "goland.sh"],
    ),
    jetbrains(
        "rider",
        "Rider",
        &["rider64.exe", "rider.exe"],
        &["rider", "Rider.app/Contents/MacOS/rider"],
        &["rider", "rider.sh"],
    ),
    jetbrains(
        "clion",
        "CLion",
        &["clion64.exe", "clion.exe"],
        &["clion", "CLion.app/Contents/MacOS/clion"],
        &["clion", "clion.sh"],
    ),
    jetbrains(
        "rustrover",
        "RustRover",
        &["rustrover64.exe", "rustrover.exe"],
        &["rustrover", "RustRover.app/Contents/MacOS/rustrover"],
        &["rustrover", "rustrover.sh"],
    ),
    jetbrains(
        "datagrip",
        "DataGrip",
        &["datagrip64.exe", "datagrip.exe"],
        &["datagrip", "DataGrip.app/Contents/MacOS/datagrip"],
        &["datagrip", "datagrip.sh"],
    ),
    Tool {
        id: "winmerge",
        name: "WinMerge",
        prefix: &[],
        windows: &["WinMergeU.exe", "WinMerge/WinMergeU.exe"],
        macos: &[],
        linux: &[],
    },
    Tool {
        id: "beyond-compare",
        name: "Beyond Compare",
        prefix: &[],
        windows: &[
            "BCompare.exe",
            "Beyond Compare 5/BCompare.exe",
            "Beyond Compare 4/BCompare.exe",
        ],
        macos: &["bcompare", "Beyond Compare.app/Contents/MacOS/bcomp"],
        linux: &["bcompare"],
    },
    Tool {
        id: "meld",
        name: "Meld",
        prefix: &[],
        windows: &["Meld.exe", "Meld/Meld.exe"],
        macos: &["meld", "Meld.app/Contents/MacOS/Meld"],
        linux: &["meld"],
    },
    Tool {
        id: "kdiff3",
        name: "KDiff3",
        prefix: &[],
        windows: &["kdiff3.exe", "KDiff3/kdiff3.exe", "KDiff3/bin/kdiff3.exe"],
        macos: &["kdiff3", "kdiff3.app/Contents/MacOS/kdiff3"],
        linux: &["kdiff3"],
    },
    Tool {
        id: "p4merge",
        name: "P4Merge",
        prefix: &[],
        windows: &["p4merge.exe", "Perforce/p4merge.exe"],
        macos: &["p4merge", "p4merge.app/Contents/Resources/launchp4merge"],
        linux: &["p4merge"],
    },
    Tool {
        id: "diffmerge",
        name: "DiffMerge",
        prefix: &[],
        windows: &["sgdm.exe", "SourceGear/Common/DiffMerge/sgdm.exe"],
        macos: &["diffmerge", "DiffMerge.app/Contents/MacOS/DiffMerge"],
        linux: &["diffmerge"],
    },
    Tool {
        id: "kaleidoscope",
        name: "Kaleidoscope",
        prefix: &[],
        windows: &[],
        macos: &["ksdiff"],
        linux: &[],
    },
];

pub(super) struct Catalog(Vec<(&'static Tool, Option<PathBuf>)>);

impl Catalog {
    pub(super) fn discover() -> Self {
        let search = SearchPaths::from_environment();
        Self(
            TOOLS
                .iter()
                .filter(|tool| !tool.candidates().is_empty())
                .map(|tool| (tool, search.find(tool)))
                .collect(),
        )
    }

    pub(super) fn menu(&self) -> Vec<ExternalDiffTool> {
        self.0
            .iter()
            .map(|(tool, path)| ExternalDiffTool {
                id: tool.id,
                name: tool.name,
                detected: path.is_some(),
            })
            .collect()
    }

    pub(super) fn launcher(&self, preference: &ExternalDiffPreference) -> io::Result<Launcher> {
        let (tool, detected) = self
            .0
            .iter()
            .find(|(tool, _)| tool.id == preference.tool)
            .ok_or_else(|| io::Error::other("Choose a comparison tool available on this system"))?;
        let path = preference.executable.as_deref().or(detected.as_deref());
        path.and_then(|path| Launcher::new(tool, path)).ok_or_else(|| io::Error::other(format!(
            "Could not find the {} launcher. Choose its executable or export both files instead.", tool.name
        )))
    }
}

struct SearchPaths {
    commands: Vec<PathBuf>,
    installs: Vec<PathBuf>,
    jetbrains_bins: Vec<PathBuf>,
}

impl SearchPaths {
    fn from_environment() -> Self {
        let mut commands: Vec<_> = env::var_os("PATH")
            .iter()
            .flat_map(env::split_paths)
            .filter(|path| path.is_absolute())
            .collect();
        let mut installs = Vec::new();
        let mut jetbrains_bins = Vec::new();
        match env::consts::OS {
            "windows" => {
                installs.extend(
                    env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Programs")),
                );
                installs.extend(
                    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
                        .into_iter()
                        .filter_map(env::var_os)
                        .map(PathBuf::from),
                );
                installs.retain(|path| path.is_absolute());
                for root in &installs {
                    jetbrains_bins.extend(child_dirs(root).map(|path| path.join("bin")));
                    jetbrains_bins
                        .extend(child_dirs(&root.join("JetBrains")).map(|path| path.join("bin")));
                }
                jetbrains_bins.sort_unstable();
                jetbrains_bins.reverse();
            }
            "macos" => {
                installs.push(PathBuf::from("/Applications"));
                installs.extend(
                    env::var_os("HOME").map(|path| PathBuf::from(path).join("Applications")),
                );
                commands.extend(
                    ["/opt/homebrew/bin", "/usr/local/bin"]
                        .into_iter()
                        .map(PathBuf::from),
                );
            }
            "linux" => {
                commands
                    .extend(env::var_os("HOME").map(|path| PathBuf::from(path).join(".local/bin")));
                commands.extend(
                    ["/usr/local/bin", "/usr/bin", "/snap/bin"]
                        .into_iter()
                        .map(PathBuf::from),
                );
            }
            _ => {}
        }
        Self {
            commands,
            installs,
            jetbrains_bins,
        }
    }

    fn find(&self, tool: &'static Tool) -> Option<PathBuf> {
        tool.candidates().iter().find_map(|candidate| {
            let roots = if candidate.contains('/') {
                &self.installs
            } else {
                &self.commands
            };
            roots
                .iter()
                .chain(
                    self.jetbrains_bins
                        .iter()
                        .filter(|_| tool.prefix == ["diff"]),
                )
                .flat_map(|root| {
                    let path = root.join(candidate);
                    let sibling = (cfg!(windows) && root.ends_with("bin"))
                        .then(|| root.parent().map(|root| root.join(candidate)))
                        .flatten();
                    std::iter::once(path).chain(sibling)
                })
                .find(|path| Launcher::new(tool, path).is_some())
        })
    }
}

fn child_dirs(root: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
}

pub(super) struct Launcher {
    tool: &'static Tool,
    path: PathBuf,
    #[cfg(windows)]
    electron_cli: Option<PathBuf>,
}

impl Launcher {
    fn new(tool: &'static Tool, path: &Path) -> Option<Self> {
        if !is_executable(path) {
            return None;
        }
        #[cfg(windows)]
        let electron_cli = match tool.id {
            "vscode" => Some(electron_cli(path, "code")?),
            "vscode-insiders" => Some(electron_cli(path, "code-insiders")?),
            "vscodium" => Some(electron_cli(path, "codium")?),
            "cursor" => Some(electron_cli(path, "cursor")?),
            _ => None,
        };
        Some(Self {
            tool,
            path: path.to_owned(),
            #[cfg(windows)]
            electron_cli,
        })
    }

    fn command(&self, pair: [&Path; 2]) -> Command {
        let mut command = Command::new(&self.path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.creation_flags(CREATE_NO_WINDOW);
            if let Some(cli) = &self.electron_cli {
                command
                    .env("ELECTRON_RUN_AS_NODE", "1")
                    .env_remove("VSCODE_DEV")
                    .arg(cli);
            }
        }
        command
            .args(self.tool.prefix)
            .args(pair)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    pub(super) fn open(&self, pair: [&Path; 2]) -> io::Result<()> {
        async_process::Command::from(self.command(pair))
            .spawn()
            .map(|_| ())
            .map_err(|error| {
                io::Error::other(format!("Could not launch {}: {error}", self.tool.name))
            })
    }
}

fn is_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
}

#[cfg(windows)]
fn electron_cli(exe: &Path, basename: &str) -> Option<PathBuf> {
    const CLI: &str = "resources\\app\\out\\cli.js";
    let root = exe.parent()?;
    let wrapper = root.join("bin").join(format!("{basename}.cmd"));
    if let Ok(wrapper) = fs::read_to_string(wrapper) {
        let version = wrapper
            .lines()
            .filter_map(|line| {
                let (_, entry) = line.rsplit_once("\"%~dp0..\\")?;
                let (folder, _) = entry.split_once(&format!("\\{CLI}\""))?;
                (folder.len() == 10 && folder.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .then_some(folder)
            })
            .next();
        if let Some(version) = version {
            let cli = root.join(version).join(CLI);
            return cli.is_file().then_some(cli);
        }
    }
    let cli = root.join(CLI);
    cli.is_file().then_some(cli)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn tool_ids_are_unique() {
        for (index, tool) in TOOLS.iter().enumerate() {
            assert!(!TOOLS[..index].iter().any(|other| other.id == tool.id));
        }
    }

    #[test]
    fn launches_with_two_separate_paths_in_chronological_order() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("editor.exe");
        let older = root.path().join("older & previous.json");
        let newer = root.path().join("newer value.json");
        for (id, prefix) in [
            ("zed", Some("--diff")),
            ("idea", Some("diff")),
            ("winmerge", None),
        ] {
            let tool = TOOLS.iter().find(|tool| tool.id == id).unwrap();
            let launcher = Launcher {
                tool,
                path: path.clone(),
                #[cfg(windows)]
                electron_cli: None,
            };
            let command = launcher.command([&older, &newer]);
            assert_eq!(command.get_program(), path.as_os_str());
            assert!(
                command.get_args().eq(prefix
                    .map(OsStr::new)
                    .into_iter()
                    .chain([older.as_os_str(), newer.as_os_str()]))
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn discovers_portable_code_and_uses_the_active_cli_without_running_the_wrapper() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let exe = root.path().join("Code.exe");
        fs::create_dir(&bin).unwrap();
        fs::write(&exe, "").unwrap();
        let wrapper = bin.join("code.cmd");
        fs::write(
            &wrapper,
            r#""%~dp0..\Code.exe" "%~dp0..\661626d0e7\resources\app\out\cli.js" %*"#,
        )
        .unwrap();
        let cli = root
            .path()
            .join("661626d0e7")
            .join("resources\\app\\out\\cli.js");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::write(&cli, "").unwrap();
        let search = SearchPaths {
            commands: vec![bin],
            installs: vec![],
            jetbrains_bins: vec![],
        };
        let tool = TOOLS.iter().find(|tool| tool.id == "vscode").unwrap();
        assert_eq!(search.find(tool).as_ref(), Some(&exe));
        assert!(Launcher::new(tool, &wrapper).is_none());
        let launcher = Launcher::new(tool, &exe).unwrap();
        let older = root.path().join("older.json");
        let newer = root.path().join("newer.json");
        let command = launcher.command([&older, &newer]);
        assert!(command.get_args().eq([
            cli.as_os_str(),
            OsStr::new("--diff"),
            older.as_os_str(),
            newer.as_os_str()
        ]));
        assert!(command.get_envs().any(|(key, value)| key == "ELECTRON_RUN_AS_NODE" && value == Some(OsStr::new("1"))));
    }
}
