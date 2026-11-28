[Setup]
AppId=io.github.hanhan666666.MQTTExplorerNext
AppName=MQTT Explorer Next
AppVersion={#AppVersion}
AppPublisher=hanhan666666
DefaultDirName={localappdata}\Programs\MQTT Explorer Next
DefaultGroupName=MQTT Explorer Next
DisableProgramGroupPage=no
AllowNoIcons=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.10240
UninstallDisplayIcon={app}\mqtt-explorer-next.exe
OutputBaseFilename=mqtt-explorer-next-setup
Compression=lzma2
SolidCompression=yes
VersionInfoDescription=MQTT Explorer Next Setup
VersionInfoProductTextVersion={#AppVersion}
#ifdef AppNumericVersion
VersionInfoVersion={#AppNumericVersion}
#endif

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "mqtt-explorer-next.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "EVALUATION.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "USER-GUIDE.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}\docs"; Flags: ignoreversion
#ifdef IncludeNotices
Source: "THIRD-PARTY-NOTICES"; DestDir: "{app}\docs"; Flags: ignoreversion
#endif
#ifdef IncludeCompilerLicense
Source: "INNO-SETUP-LICENSE.txt"; DestDir: "{app}\docs"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\MQTT Explorer Next"; Filename: "{app}\mqtt-explorer-next.exe"
Name: "{userdesktop}\MQTT Explorer Next"; Filename: "{app}\mqtt-explorer-next.exe"; Tasks: desktopicon
