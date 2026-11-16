# Windows portable packaging

This recipe creates a local evaluation ZIP. It is not an installer, a signed release, or a validated upgrade path. License determination for the original project and a complete third-party notices review remain open; do not treat the ZIP as redistribution-ready.

Prerequisites: Windows 10 or later, the repository's pinned Rust MSVC toolchain, Visual Studio 2022 C++ Build Tools with the Windows SDK, and CMake on PATH. From the repository root in PowerShell 7:

```powershell
cargo build --release --locked -p desktop
if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
New-Item -ItemType Directory -Path 'dist' -ErrorAction SilentlyContinue
./packaging/windows/package.ps1 -OutputZip './dist/mqtt-explorer-next-windows-x64.zip'
```

The script requires the release executable and user guide to exist, creates a new ZIP without overwriting an existing path, and includes the executable, portable instructions and user guide. A failed archive creation may leave a partial ZIP; inspect or remove that exact file before retrying. It does not install, upgrade, remove user data, sign binaries, generate third-party notices or publish artifacts.

For local verification, extract to a fresh directory and run `desktop.exe --version`, `desktop.exe --help`, and `desktop.exe --smoke-test --data-dir PATH` with a disposable data directory, then manually verify normal launch and exit. These checks do not establish installer, upgrade, accessibility or cross-platform acceptance.
