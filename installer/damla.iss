; Damla — Windows Kurulum Betiği (Inno Setup 6)
;
; Kullanım:
;   ISCC.exe /DAppVersion=0.1.0 installer\damla.iss
;
; Not: 4 harici araç (yt-dlp, deno, N_m3u8DL-RE, ffmpeg/ffprobe) kurulum
; paketine KESİNLİKLE gömülmez; ilk açılışta SHA-256 doğrulamalı indirilir.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#ifndef BuildDir
  #define BuildDir "..\target\release"
#endif

#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#define AppName "Damla"
#define AppExeName "Damla.exe"
#define BridgeExeName "damla-bridge.exe"

[Setup]
AppId={{8E9A3F64-7B41-4A1E-9C35-3F6D2A7D5C18}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Damla
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Damla-Setup
SetupIconFile=..\crates\damla-app\icons\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#BuildDir}\damla-app.exe"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "{#BuildDir}\{#BridgeExeName}"; DestDir: "{app}"; DestName: "{#BridgeExeName}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#BridgeExeName}"; Parameters: "--register"; Flags: runhidden
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\{#BridgeExeName}"; Parameters: "--unregister"; Flags: runhidden; RunOnceId: "DamlaBridgeUnregister"

[UninstallDelete]
Type: files; Name: "{localappdata}\Damla\app_binary_path.txt"
