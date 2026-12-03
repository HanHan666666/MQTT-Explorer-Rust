[Setup]
AppId=io.github.hanhan666666.MQTTExplorerRust
AppName=MQTT Explorer Rust
AppVersion={#AppVersion}
AppPublisher=hanhan666666
DefaultDirName={localappdata}\Programs\MQTT Explorer Rust
DefaultGroupName=MQTT Explorer Rust
DisableProgramGroupPage=no
AllowNoIcons=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.10240
SetupIconFile=app.ico
UninstallDisplayIcon={app}\mqtt-explorer-rust.exe
OutputBaseFilename=mqtt-explorer-rust-setup
Compression=lzma2
SolidCompression=yes
VersionInfoDescription=MQTT Explorer Rust Setup
VersionInfoProductTextVersion={#AppVersion}
#ifdef AppNumericVersion
VersionInfoVersion={#AppNumericVersion}
#endif

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "mqtt-explorer-rust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "mqtt-explorer-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "SKILL.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "EVALUATION.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "USER-GUIDE.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "ICON-NOTICE.txt"; DestDir: "{app}\docs"; Flags: ignoreversion
#ifdef IncludeNotices
Source: "THIRD-PARTY-NOTICES"; DestDir: "{app}\docs"; Flags: ignoreversion
#endif
#ifdef IncludeCompilerLicense
Source: "INNO-SETUP-LICENSE.txt"; DestDir: "{app}\docs"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\MQTT Explorer Rust"; Filename: "{app}\mqtt-explorer-rust.exe"; AppUserModelID: "io.github.hanhan666666.MQTTExplorerRust"
Name: "{userdesktop}\MQTT Explorer Rust"; Filename: "{app}\mqtt-explorer-rust.exe"; AppUserModelID: "io.github.hanhan666666.MQTTExplorerRust"; Tasks: desktopicon
