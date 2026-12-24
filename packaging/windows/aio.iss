; All-in-One Windows User Installer (Inno Setup 6)
;
; Keep AppId permanently fixed across releases so future installers upgrade in-place
; without creating duplicate "Installed Apps" entries or touching %LOCALAPPDATA%\all-in-one.

#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

#ifndef MySourceExe
  #define MySourceExe "..\..\target\release\aio.exe"
#endif

#ifndef MyOutputDir
  #define MyOutputDir "..\..\dist\windows"
#endif

#ifndef MyOutputBase
  #define MyOutputBase "All-in-One-Setup-x64"
#endif

[Setup]
AppId={{8F6D3C1A-4B2E-4A9F-9C7E-2D5A1B8E4F30}
AppName=All-in-One
AppVersion={#MyAppVersion}
AppVerName=All-in-One {#MyAppVersion}
AppPublisher=All-in-One
DefaultDirName={autopf}\All-in-One
DefaultGroupName=All-in-One
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#MyOutputDir}
OutputBaseFilename={#MyOutputBase}
SetupIconFile=..\..\crates\app\assets\icons\aio.ico
UninstallDisplayIcon={app}\aio.exe
UninstallDisplayName=All-in-One
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=aio.exe
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MySourceExe}"; DestDir: "{app}"; DestName: "aio.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\NOTICE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\All-in-One"; Filename: "{app}\aio.exe"
Name: "{autodesktop}\All-in-One"; Filename: "{app}\aio.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\aio.exe"; Description: "{cm:LaunchProgram,All-in-One}"; Flags: nowait postinstall skipifsilent
