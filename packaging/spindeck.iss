; Inno Setup script for SpinDeck (Windows x64 & ARM64)
; Build from the repository root with:
;   iscc /DAppVersion=0.1.17 /DSourceDir=dist\spindeck-win-x64 /DOutputBaseFilename=SpinDeck-Setup-x86_64 /DArchMode=x64 packaging\spindeck.iss

#ifndef AppVersion
  #define AppVersion "0.1.17"
#endif

#ifndef SourceDir
  #define SourceDir "..\dist\spindeck-win-x64"
#endif

#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#ifndef OutputBaseFilename
  #define OutputBaseFilename "SpinDeck-Setup-x86_64"
#endif

#ifndef ArchMode
  #define ArchMode "x64"
#endif

[Setup]
AppId={{8D6E6B7A-3F5A-4E9C-9B2D-7C1A5F4E8D21}
AppName=SpinDeck
AppVersion={#AppVersion}
AppVerName=SpinDeck {#AppVersion}
AppPublisher=Not-Montana
AppPublisherURL=https://github.com/Not-Montana/SpinDeck
AppSupportURL=https://github.com/Not-Montana/SpinDeck/issues
AppUpdatesURL=https://github.com/Not-Montana/SpinDeck/releases
DefaultDirName={localappdata}\Programs\SpinDeck
DefaultGroupName=SpinDeck
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
SetupIconFile={#SourceDir}\spindeck-darkmode.ico
UninstallDisplayIcon={app}\spindeck.ico
UninstallDisplayName=SpinDeck
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
#if ArchMode == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs; Excludes: "*.ps1"
; Place a theme-matched spindeck.ico for shortcuts and Add/Remove Programs
Source: "{#SourceDir}\spindeck-darkmode.ico"; DestDir: "{app}"; DestName: "spindeck.ico"; Flags: ignoreversion; Check: UseDarkIcon
Source: "{#SourceDir}\spindeck-lightmode.ico"; DestDir: "{app}"; DestName: "spindeck.ico"; Flags: ignoreversion; Check: not UseDarkIcon

[Icons]
Name: "{autoprograms}\SpinDeck"; Filename: "{app}\spindeck.exe"; WorkingDir: "{app}"; IconFilename: "{app}\spindeck.ico"; Comment: "10-foot TV optical disc and media player"
Name: "{autodesktop}\SpinDeck"; Filename: "{app}\spindeck.exe"; WorkingDir: "{app}"; IconFilename: "{app}\spindeck.ico"; Comment: "10-foot TV optical disc and media player"; Tasks: desktopicon

[Run]
Filename: "{app}\spindeck.exe"; Description: "{cm:LaunchProgram,SpinDeck}"; Flags: nowait postinstall skipifsilent

[Code]
function UseDarkIcon: Boolean;
var
  AppsUseLightTheme: Cardinal;
begin
  Result := True;
  if RegQueryDWordValue(
       HKEY_CURRENT_USER,
       'Software\Microsoft\Windows\CurrentVersion\Themes\Personalize',
       'AppsUseLightTheme',
       AppsUseLightTheme) then
  begin
    Result := (AppsUseLightTheme = 0);
  end;
end;
