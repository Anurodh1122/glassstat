; GlassStat setup (Inno Setup 6.3 or newer). Installs to Program Files with one administrator
; approval: FPS and CPU temperature need a logon task with full rights.
; From the repository root:
;   cargo build --release
;   pwsh installer/notices.ps1
;   iscc /DAppVersion=<version in Cargo.toml> installer/glassstat.iss
; Output: installer/out/glassstat-setup-<version>.exe

#define AppName "GlassStat"
#define ExeName "glassstat.exe"
; These repeat the app. `the_setup_knows_the_app` in src/install.rs fails when they differ.
#define MutexName "Local\glassstat-single"
#define WindowClass "GlassStatTray"
; WM_APP + 2: quit.
#define WmQuit "32770"

#ifndef AppVersion
  #error pass /DAppVersion=x.y.z
#endif

[Setup]
; Never change AppId: upgrades and the uninstaller are found by it.
AppId={{9B4E2C17-6A53-4D8E-B0F1-3C7A5E92D846}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
VersionInfoVersion={#AppVersion}
PrivilegesRequired=admin
DefaultDirName={autopf}\{#AppName}
; the program trusts only this folder, so it cannot be chosen
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
LicenseFile=..\LICENSE
SetupIconFile=glassstat.ico
UninstallDisplayIcon={app}\{#ExeName}
OutputDir=out
OutputBaseFilename=glassstat-setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The app is asked to quit by the code below.
CloseApplications=no

[Files]
Source: "..\target\release\{#ExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "out\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#ExeName}"

[Code]
// Asks a running copy to quit. Only one that does not answer in 15 seconds (stuck) is forced.
function CloseApp: Boolean;
var
  Wnd: HWND;
  I, Code: Integer;
begin
  for I := 0 to 59 do
  begin
    if not CheckForMutexes('{#MutexName}') then break;
    // repeated now and then: the window may not exist yet if the app is just starting
    if (I mod 10) = 0 then
    begin
      Wnd := FindWindowByClassName('{#WindowClass}');
      if Wnd <> 0 then PostMessage(Wnd, {#WmQuit}, 0, 0);
    end;
    Sleep(250);
  end;
  if CheckForMutexes('{#MutexName}') then
  begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im {#ExeName} /im win-stats.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  // the file is freed a moment after the name
  Sleep(500);
  Result := not CheckForMutexes('{#MutexName}');
end;

var
  Upgrade: Boolean;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  // before the files are copied: an upgrade keeps "Start with Windows" as it was
  Upgrade := FileExists(ExpandConstant('{app}\{#ExeName}'));
  if not CloseApp then
    Result := 'GlassStat is still running. Quit it from its tray icon, then run Setup again.';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  Params: String;
begin
  if CurStep <> ssPostInstall then exit;
  Params := '--setup-done "' + RemoveBackslashUnlessRoot(ExpandConstant('{src}')) + '"';
  if Upgrade then Params := Params + ' --upgrade';
  if not Exec(ExpandConstant('{app}\{#ExeName}'), Params,
       '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    SuppressibleMsgBox('Installed, but the startup task could not be created. Start GlassStat from the Start menu.',
      mbInformation, MB_OK, IDOK);
end;

function InitializeUninstall: Boolean;
begin
  Result := CloseApp;
  if not Result then
    SuppressibleMsgBox('GlassStat is still running. Quit it from its tray icon, then uninstall again.', mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
  Code: Integer;
begin
  if CurUninstallStep = usUninstall then
    Exec(ExpandConstant('{app}\{#ExeName}'), '--setup-remove', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if CurUninstallStep <> usPostUninstall then exit;
  Data := ExpandConstant('{userappdata}\GlassStat');
  // Silent uninstalls keep the settings. A message box alone would still show with /VERYSILENT.
  if DirExists(Data) and not UninstallSilent then
    if SuppressibleMsgBox('Also delete GlassStat''s settings and log?' + #13#10#13#10 + Data,
         mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(Data, True, True, True);
end;
