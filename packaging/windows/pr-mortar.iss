; Inno Setup 6 installer script for PR Mortar Calculator (Windows x86_64).
; Builds an offline-ready wizard installer with all 84 packed PR:BF2 maps,
; per-user default install (zero UAC prompt, optional all-users dialog),
; Start Menu & optional Desktop shortcuts, and clean Uninstall entry.

#ifndef AppVersion
  #define AppVersion "2.4.0"
#endif
#ifndef BinPath
  #define BinPath "..\..\target\release\pr-mortar.exe"
#endif
#ifndef MapsDir
  #define MapsDir "..\..\packed_maps"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
AppId={{8B7D4F31-9C26-4E1B-A8D0-5F3E912C4A7E}
AppName=PR Mortar Calculator
AppVersion={#AppVersion}
AppVerName=PR Mortar Calculator {#AppVersion}
AppPublisher=Zaki Sutrisno & Contributors
AppPublisherURL=https://github.com/zadzanl/Project-Reality-Mortar-Calculator
AppSupportURL=https://github.com/zadzanl/Project-Reality-Mortar-Calculator/issues
AppUpdatesURL=https://github.com/zadzanl/Project-Reality-Mortar-Calculator/releases
DefaultDirName={autopf}\PR Mortar Calculator
DefaultGroupName=PR Mortar Calculator
AllowNoIcons=yes
LicenseFile=..\..\LICENSE
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\crates\pr-app\assets\icon.ico
UninstallDisplayIcon={app}\pr-mortar.exe
UninstallDisplayName=PR Mortar Calculator
OutputDir={#OutDir}
OutputBaseFilename=pr-mortar-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/fast
SolidCompression=no
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
; `.prmap`, `.prdsm`, and `.prroad` archives are already compressed; storing without
; recompression makes CI packaging and user installation much faster.
Source: "{#MapsDir}\*.prmap"; DestDir: "{app}\packed_maps"; Flags: ignoreversion nocompression
Source: "{#MapsDir}\*.prdsm"; DestDir: "{app}\packed_maps"; Flags: ignoreversion nocompression skipifsourcedoesntexist
Source: "{#MapsDir}\*.prroad"; DestDir: "{app}\packed_maps"; Flags: ignoreversion nocompression skipifsourcedoesntexist
Source: "{#MapsDir}\manifest.json"; DestDir: "{app}\packed_maps"; Flags: ignoreversion

[Icons]
Name: "{group}\PR Mortar Calculator"; Filename: "{app}\pr-mortar.exe"
Name: "{group}\{cm:UninstallProgram,PR Mortar Calculator}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\PR Mortar Calculator"; Filename: "{app}\pr-mortar.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\pr-mortar.exe"; Description: "{cm:LaunchProgram,PR Mortar Calculator}"; Flags: nowait postinstall skipifsilent
