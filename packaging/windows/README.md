# Windows portable packaging

This recipe creates a local evaluation ZIP. It is not an installer, a signed release, or a validated upgrade path. License determination for the original project and a complete third-party notices review remain open; do not treat the ZIP as redistribution-ready.

Prerequisites: Windows 10 or later, the repository's pinned Rust MSVC toolchain, Visual Studio 2022 C++ Build Tools with the Windows SDK, and CMake on PATH. From the repository root in PowerShell 7:

```powershell
cargo build --release --locked -p mqtt-explorer-rust
if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
New-Item -ItemType Directory -Path 'dist' -ErrorAction SilentlyContinue
./packaging/windows/package.ps1 -OutputZip './dist/mqtt-explorer-rust-0.1.2-windows-x64.zip'
```

The script packages the existing `target/release/mqtt-explorer-rust.exe`; it does not build it or establish that it matches the current source. Run the build command above immediately before packaging. It produces a Windows GUI executable that opens without a console. For terminal output, use the development build or enable `--features console` on a separate troubleshooting build. The script creates a new ZIP without overwriting an existing path and includes the executable, instructions, user guide, and application icon notice. A failed archive creation may leave a partial ZIP; inspect or remove that exact file before retrying. It does not install, upgrade, remove user data, sign binaries, generate third-party notices or publish artifacts.

The script uses the smallest standard Deflate setting available on current PowerShell versions and falls back to the previous setting on older runtimes. Windows Explorer can extract the ZIP. For a smaller optional download, use 7-Zip to create a `.7z` archive from the three extracted files. From the extracted directory, choose an unused output path outside that directory:

```powershell
7z a -t7z -mx=9 ../mqtt-explorer-rust-0.1.2-windows-x64.7z mqtt-explorer-rust.exe README.md USER-GUIDE.md ICON-NOTICE.txt
```

Both formats change only the download size. The extracted executable is unchanged.

For local verification, inspect the ZIP entries, extract to a fresh directory, and run `mqtt-explorer-rust.exe --smoke-test --data-dir PATH` with a disposable data directory. Use a launcher that waits for the GUI process and checks its exit code, such as PowerShell's `Start-Process -Wait -PassThru`. Redirect stdout to a file if checking `--version` or `--help` in the GUI build. Then launch the executable from Explorer, verify that it opens without a console, and close it normally. These checks do not establish installer, upgrade, accessibility or cross-platform acceptance.

Before distributing a local ZIP, review the license and notice obligations of the actual shipped dependencies; it contains the [icon notice](../../apps/desktop/resources/ICON-NOTICE.txt) but not the full release notices. The checked-in ICO is embedded in the executable. Hosted release packaging additionally verifies the installer and portable icon resources and checks that the installed executable matches the portable file.
