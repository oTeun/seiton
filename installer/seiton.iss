; Seiton Windows installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   iscc /DAppVersion=0.1.42 /DSourceDir=dist\seiton /DOutputDir=dist installer\seiton.iss
; Per-user install (no admin prompt) into %LOCALAPPDATA%\Programs\Seiton. Settings, the
; database and logs live in the user data folder, so upgrades and uninstalls keep them.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NumericVersion
  ; Windows file-version field: digits and dots only (no "-pr.1" suffix).
  #define NumericVersion AppVersion
#endif
#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
; Stable id: never change it, upgrades find the previous install through it.
AppId={{6F1B7C2E-3A9D-4F51-9C1E-5E7A2B8D4C10}
AppName=Seiton
AppVersion={#AppVersion}
AppVerName=Seiton {#AppVersion}
AppPublisher=Seiton contributors
AppPublisherURL=https://github.com/oTeun/seiton
AppSupportURL=https://github.com/oTeun/seiton/issues
DefaultDirName={localappdata}\Programs\Seiton
DefaultGroupName=Seiton
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
; Inno Setup 6.7 enables RedirectionGuard on Setup by default, and a non-elevated Setup passes it
; on to the Seiton it starts after installing. That Seiton then cannot follow junctions made by
; the user, such as Scoop's `apps\mpv\current` or linked library folders. A per-user install
; writes only where the user can already write, so the guard protects nothing here.
RedirectionGuard=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=seiton-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE
; Relative to this script; the exe embeds the same icon (app/build.rs), which the Start menu
; and desktop shortcuts and Apps & features pick up.
SetupIconFile=..\assets\icon\seiton.ico
UninstallDisplayIcon={app}\seiton.exe
UninstallDisplayName=Seiton
; Seiton keeps running in the tray; close it before replacing the exe.
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#NumericVersion}

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\seiton.exe"; DestDir: "{app}"; Flags: ignoreversion
; The built-in player's library, only in builds that have it (#405).
Source: "{#SourceDir}\libmpv-2.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; The AppUserModelID matches the one Seiton registers for its notifications (seiton-platform).
Name: "{autoprograms}\Seiton"; Filename: "{app}\seiton.exe"; AppUserModelID: "Seiton.Seiton"
Name: "{autodesktop}\Seiton"; Filename: "{app}\seiton.exe"; AppUserModelID: "Seiton.Seiton"; Tasks: desktopicon

[Run]
Filename: "{app}\seiton.exe"; Description: "{cm:LaunchProgram,Seiton}"; Flags: nowait postinstall skipifsilent
; In-app updates invoke setup with /SILENT /SP- /relaunch=1 so Seiton reopens once replaced,
; while ordinary silent installs (winget, scripted deploys) stay quiet.
Filename: "{app}\seiton.exe"; Flags: nowait skipifnotsilent; Check: ShouldRelaunch

[UninstallRun]
Filename: "{cmd}"; Parameters: "/C taskkill /IM seiton.exe /F"; Flags: runhidden; RunOnceId: "StopSeiton"

[Code]
function ShouldRelaunch: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;
