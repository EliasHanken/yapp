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
; YAPP may run with its window away, as an icon by the clock. Setup asks it to close through
; Windows' Restart Manager, and with "force" ends one that doesn't, so an update goes on.
CloseApplications=force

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

[Code]
{ CloseApplications is for Setup only: the uninstaller would leave a YAPP that runs, and its
  program, where they are. }
const
  { The window behind the icon by the clock (apps/desktop-gpui/src/staying/windows.rs). It's
    there while YAPP runs, and quits YAPP when it's asked to close. }
  ClockIcon = 'YAPPClockIcon';
  WM_CLOSE = $0010;

{ Ask YAPP to quit and wait up to 10 seconds. Its program can only be deleted once it ended. }
function YappIsGone: Boolean;
var
  Icon: HWND;
  Exe: String;
  Tries: Integer;
begin
  Exe := ExpandConstant('{app}\YAPP.exe');
  Icon := FindWindowByClassName(ClockIcon);
  if Icon <> 0 then
    PostMessage(Icon, WM_CLOSE, 0, 0);
  Tries := 40;
  while FileExists(Exe) and not DeleteFile(Exe) and (Tries > 0) do
  begin
    Sleep(250);
    Tries := Tries - 1;
  end;
  Result := not FileExists(Exe);
end;

{ After "Do you want to remove YAPP?", before anything is removed. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    while not YappIsGone do
      if SuppressibleMsgBox('YAPP is still open. Quit it, then press Retry.', mbError,
        MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
        Abort;
    { There if starting with Windows was chosen (apps/desktop-gpui/src/startup/windows.rs). }
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'YAPP');
  end;
end;
