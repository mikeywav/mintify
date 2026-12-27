; Inno Setup script for Mintify
; build with installer\build-installer.ps1

#define MyAppName "Mintify"
#define MyAppVersion "0.1.6"
#define MyAppPublisher "mikey.wav"
#define MyAppURL "https://github.com/mikeywav/"
#define MyAppExeName "mintify.exe"
; folder containing mintify.exe (passed in by the build script)
#ifndef ExeDir
  #define ExeDir "..\target\release"
#endif

[Setup]
AppId={{8F3C2A51-6B7D-4E2A-9C1F-4D5E6A7B8C90}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
AppCopyright=(c) 2026 {#MyAppPublisher}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoVersion={#MyAppVersion}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
; legal notice as the first page, has to be accepted
LicenseFile=hinweise.txt
OutputDir=..\dist
OutputBaseFilename=Mintify-Setup-{#MyAppVersion}
SetupIconFile=..\assets\mintify.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/ultra
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "german"; MessagesFile: "compiler:Languages\German.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "autostart"; Description: "Mintify beim Windows-Start öffnen"; GroupDescription: "Weitere Optionen:"; Flags: unchecked

[Files]
Source: "{#ExeDir}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "hinweise.txt"; DestDir: "{app}"; DestName: "Hinweise.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autoprograms}\{#MyAppName} – Hinweise"; Filename: "{app}\Hinweise.txt"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon
Name: "{userstartup}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: autostart

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent
; updates from inside Mintify run the installer silently: start Mintify again afterwards
Filename: "{app}\{#MyAppExeName}"; Flags: nowait; Check: WizardSilent

[UninstallRun]
; stop Mintify and the Soloist it started (leaves Spotifast's Soloist alone)
Filename: "powershell.exe"; Parameters: "-NoProfile -WindowStyle Hidden -Command ""Get-Process mintify -ErrorAction SilentlyContinue | Stop-Process -Force; Get-Process soloist -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -like '*\mintify\soloist\*' } | Stop-Process -Force"""; Flags: runhidden; RunOnceId: "StopMintify"

[Code]
// ask whether settings, logins and the downloaded player should be removed too
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    if MsgBox('Sollen auch deine Mintify-Einstellungen, Logins, Themes und der heruntergeladene Spotify-Player gelöscht werden?',
      mbConfirmation, MB_YESNO) = IDYES then
      DelTree(ExpandConstant('{userappdata}\mintify'), True, True, True);
  end;
end;
