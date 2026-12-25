; YAPP for Windows (beta slice 4): a per-user install, no admin prompt, that registers
; yapp:// links. Built in .github/workflows/desktop-release.yml by Inno Setup's ISCC,
; which the windows-2025 runner image has preinstalled (docs/plans/2026-12-17-beta-slice4.md):
;   ISCC /DAppVersion=<version> /DSourceExe=<path to YAPP.exe>
;        /DTermExe=<path to yapp-term.exe> /DGameExe=<path to yapp-game.exe>
;        /DPanelExe=<path to yapp-panel.exe>
;        /O<output dir> yapp.iss
;
; PrivilegesRequired=lowest, {autopf} (the per-user Programs folder) and HKA (here
; HKEY_CURRENT_USER) follow Inno's docs on non-administrative installs, cited in the
; plan. The yapp key follows Microsoft's "Registering an Application to a URI Scheme".
; Microsoft warns that whatever arrives as "%1" may come from anyone: the app takes only
; yapp://invite/<host>/<code> and asks before anything happens.

#ifndef AppVersion
  #error Pass /DAppVersion=<version>
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to YAPP.exe>
#endif
#ifndef TermExe
  #error Pass /DTermExe=<path to yapp-term.exe>
#endif
#ifndef GameExe
  #error Pass /DGameExe=<path to yapp-game.exe>
#endif
#ifndef PanelExe
  #error Pass /DPanelExe=<path to yapp-panel.exe>
#endif

[Setup]
; Never change: Windows knows an installed YAPP by it, for upgrades and uninstalling.
AppId={{0BA05CBE-722E-42DB-8A17-4B34CB891755}
AppName=YAPP
AppVersion={#AppVersion}
AppPublisher=YAPP
DefaultDirName={autopf}\YAPP
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=YAPP-{#AppVersion}-windows-x86_64-setup
UninstallDisplayIcon={app}\YAPP.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "YAPP.exe"; Flags: ignoreversion
; Shares a terminal; the app looks for it beside itself.
Source: "{#TermExe}"; DestDir: "{app}"; DestName: "yapp-term.exe"; Flags: ignoreversion
; A web game's window; only the app starts it.
Source: "{#GameExe}"; DestDir: "{app}"; DestName: "yapp-game.exe"; Flags: ignoreversion
; Keeps a person's panel going; the app copies it to its data folder, and people start that.
Source: "{#PanelExe}"; DestDir: "{app}"; DestName: "yapp-panel.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\YAPP"; Filename: "{app}\YAPP.exe"

[Registry]
; HKCU\Software\Classes\yapp: a URL protocol opened by "<app>" "%1".
Root: HKA; Subkey: "Software\Classes\yapp"; ValueType: string; ValueName: ""; ValueData: "URL:YAPP invite link"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\yapp"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\yapp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\YAPP.exe"",0"
Root: HKA; Subkey: "Software\Classes\yapp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\YAPP.exe"" ""%1"""

[Run]
Filename: "{app}\YAPP.exe"; Description: "Open YAPP"; Flags: nowait postinstall skipifsilent
