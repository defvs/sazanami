; The Windows installer (Inno Setup 6), built by .github/workflows/build.yml:
;   iscc /DSource=<folder of the app> /DAppVersion=<version> /DNumVersion=<a.b.c> /DOutputDir=<dir>
;        /DOutputName=<file name without .exe> packaging\windows\sazanami.iss
;
; For the current user by default (no administrator rights: %LOCALAPPDATA%\Programs\Sazanami), for all users on
; request (C:\Program Files\Sazanami, which also adds a Windows Firewall rule for szn). Tasks: szn on the PATH (the
; user's, or the system's for all users), a desktop shortcut. Uninstalling leaves the node's data and settings
; (%LOCALAPPDATA%\sazanami, %APPDATA%\sazanami): they hold its keys.

#ifndef Source
  #error Source (the folder of the app) is needed
#endif
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NumVersion
  #define NumVersion "0.0.0"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputName
  #define OutputName "sazanami-setup"
#endif

#define FirewallRule "Sazanami (szn)"

[Setup]
AppId={{0944EEAC-7BF0-4FD1-9AD0-283E6E19C51A}
AppName=Sazanami
AppVersion={#AppVersion}
AppVerName=Sazanami {#AppVersion}
AppPublisher=Sazanami
AppPublisherURL=https://github.com/defvs/sazanami
AppSupportURL=https://github.com/defvs/sazanami/issues
VersionInfoVersion={#NumVersion}
DefaultDirName={autopf}\Sazanami
DefaultGroupName=Sazanami
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
UsedUserAreasWarning=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesEnvironment=yes
CloseApplications=yes
LicenseFile={#Source}\LICENSE
SetupIconFile={#Source}\sazanami.ico
UninstallDisplayIcon={app}\sazanami.exe
UninstallDisplayName=Sazanami
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}

[Tasks]
Name: addtopath; Description: "Add szn (the command line) to the PATH"
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Excludes: "portable"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Sazanami"; Filename: "{app}\sazanami.exe"; IconFilename: "{app}\sazanami.ico"
Name: "{autodesktop}\Sazanami"; Filename: "{app}\sazanami.exe"; IconFilename: "{app}\sazanami.ico"; Tasks: desktopicon

[Run]
; All users: incoming connections to szn are allowed (on every network profile: Windows makes new networks Public).
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""{#FirewallRule}"""; \
  Flags: runhidden; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; \
  Parameters: "advfirewall firewall add rule name=""{#FirewallRule}"" dir=in action=allow program=""{app}\szn.exe"" enable=yes profile=any"; \
  Flags: runhidden; Check: IsAdminInstallMode; StatusMsg: "Allowing szn through Windows Firewall..."
Filename: "{app}\sazanami.exe"; Description: "{cm:LaunchProgram,Sazanami}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""{#FirewallRule}"""; \
  Flags: runhidden; Check: IsAdminInstallMode; RunOnceId: "FirewallRule"

[Code]
// szn on the PATH: the user's (HKCU\Environment) or, for all users, the system's.
function EnvRoot: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

// Where Dir is in the ;-separated list Paths (1-based, ignoring case), or 0.
function PathAt(Paths, Dir: String): Integer;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';');
end;

procedure AddToPath(Dir: String);
var
  Paths: String;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Paths) then
    Paths := '';
  if PathAt(Paths, Dir) > 0 then
    exit;
  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Paths + Dir);
end;

procedure RemoveFromPath(Dir: String);
var
  Paths: String;
  P: Integer;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Paths) then
    exit;
  P := PathAt(Paths, Dir);
  if P = 0 then
    exit;
  Delete(Paths, P, Length(Dir));
  if (P > 1) and (Paths[P - 1] = ';') then
    Delete(Paths, P - 1, 1)
  else if (P <= Length(Paths)) and (Paths[P] = ';') then
    Delete(Paths, P, 1);
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Paths);
end;

// Stops the node of the default data folder if it runs from this install (a new version replaces szn.exe; an
// uninstall removes it). Other nodes are left alone; files still in use are then handled by CloseApplications.
procedure StopNode;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\szn.exe')) then
    Exec(ExpandConstant('{app}\szn.exe'), 'stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    StopNode;
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}'))
    else
      RemoveFromPath(ExpandConstant('{app}'));
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopNode;
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
