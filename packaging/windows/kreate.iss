; Inno Setup 6 installer script for Kreate (Windows x86_64).
;
; Built in CI via:
;   ISCC.exe /DAppVersion=0.25.1 /DDistDir=..\..\dist /DOutDir=..\.. packaging\windows\kreate.iss
;
; Supports per-user installation by default (no admin required) while allowing
; administrative all-users installation via the setup dialog.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef DistDir
  #define DistDir "..\..\dist"
#endif
#ifndef OutDir
  #define OutDir "..\.."
#endif

#define AppName "Kreate"
#define AppPublisher "MinaryHub"
#define AppURL "https://github.com/MinaryHub/Kreate"
#define AppExeName "kreate.exe"

[Setup]
AppId={{8F4B7C2D-5E19-4C7A-9E3B-6D2F9A41E0C7}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
AllowNoIcons=yes
LicenseFile=..\..\LICENSE-MIT
SetupIconFile=..\..\apps\kreate\assets\kreate.ico
UninstallDisplayIcon={app}\{#AppExeName}
OutputDir={#OutDir}
OutputBaseFilename=kreate-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
#ifdef HasKoreanIsl
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "assoc"; Description: "Associate .kreate project files with {#AppName}"; GroupDescription: "File Associations:"

[Files]
Source: "{#DistDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
; Register .kreate file association under HKA (HKCU in user mode, HKLM in admin mode).
Root: HKA; Subkey: "Software\Classes\.kreate"; ValueType: string; ValueName: ""; ValueData: "Kreate.Project"; Flags: uninsdeletevalue; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Kreate.Project"; ValueType: string; ValueName: ""; ValueData: "Kreate 3D Project"; Flags: uninsdeletekey; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Kreate.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExeName},0"; Tasks: assoc
Root: HKA; Subkey: "Software\Classes\Kreate.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; Tasks: assoc

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
