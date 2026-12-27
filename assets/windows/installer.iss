; WL Studio's Windows installer (Inno Setup 6), for this user only: it needs no administrator.
; iscc /DVersion=0.6.5 /DApp=<folder of WL Studio.exe> /DOut=<folder> installer.iss
[Setup]
AppId={{5F0C6E0B-6B0F-4B39-9D0B-3C2C0E5B7A41}
AppName=WL Studio
AppVersion={#Version}
AppPublisher=WL Studio
AppPublisherURL=https://github.com/MysticMoonless/WL-Studio-Mobile
DefaultDirName={autopf}\WL Studio
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#App}\LICENSE
SetupIconFile=wl-studio.ico
UninstallDisplayIcon={app}\WL Studio.exe
OutputDir={#Out}
OutputBaseFilename=WL-Studio-Setup-{#Version}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
ChangesAssociations=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#App}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\WL Studio"; Filename: "{app}\WL Studio.exe"
Name: "{autodesktop}\WL Studio"; Filename: "{app}\WL Studio.exe"; Tasks: desktopicon

[Registry]
; WL Studio in the "Open with" list of .flm, .flp and .mid: the program that opens them now stays the default.
Root: HKA; Subkey: "Software\Classes\WLStudio.Project"; ValueType: string; ValueData: "WL Studio project"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\WLStudio.Project\DefaultIcon"; ValueType: string; ValueData: "{app}\WL Studio.exe,0"
Root: HKA; Subkey: "Software\Classes\WLStudio.Project\shell\open\command"; ValueType: string; ValueData: """{app}\WL Studio.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.flm\OpenWithProgids"; ValueType: string; ValueName: "WLStudio.Project"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.flp\OpenWithProgids"; ValueType: string; ValueName: "WLStudio.Project"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.mid\OpenWithProgids"; ValueType: string; ValueName: "WLStudio.Project"; ValueData: ""; Flags: uninsdeletevalue

[Run]
Filename: "{app}\WL Studio.exe"; Description: "{cm:LaunchProgram,WL Studio}"; Flags: nowait postinstall skipifsilent
