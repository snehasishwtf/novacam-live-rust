[Setup]
AppId={{8D6B4A2E-5F1C-4B8E-9C3D-2A7E6F1D9B04}
AppName=NovaCam Live
AppVersion=2.0.0
AppPublisher=NovaCam
DefaultDirName={autopf}\NovaCam Live
DefaultGroupName=NovaCam Live
AllowNoIcons=yes
OutputDir=dist
OutputBaseFilename=NovaCamLive-Setup-2.0.0
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=assets\novacam.ico
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayIcon={app}\novacam_live.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "target\release\novacam_live.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "target\release\*.dll"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\NovaCam Live"; Filename: "{app}\novacam_live.exe"
Name: "{group}\{cm:UninstallProgram,NovaCam Live}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\NovaCam Live"; Filename: "{app}\novacam_live.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\novacam_live.exe"; Description: "{cm:LaunchProgram,NovaCam Live}"; Flags: nowait postinstall skipifsilent
