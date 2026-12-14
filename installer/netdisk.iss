; Inno Setup 6.3+; the release build supplies the /D paths and version.
[Setup]
; Keep this ID across all releases so upgrades find the same installation.
AppId={{1A4F0246-87C2-43C8-BBB3-483FB896FBE1}
AppName=NetDisk
AppPublisher=Pablo-GNU
AppPublisherURL=https://github.com/Pablo-GNU/NetDisk
AppVersion={#NetDiskVersion}
DefaultDirName={autopf}\NetDisk
PrivilegesRequired=admin
; Restart Manager first requests a graceful shutdown. Only force a nonresponsive
; instance holding the installed executable (notably 1.1.0), never by process name.
CloseApplications=force
CloseApplicationsFilter=netdisk.exe
RestartApplications=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
SetupIconFile={#NetDiskIcon}
UninstallDisplayIcon={app}\netdisk.exe
OutputDir={#OutputPath}
OutputBaseFilename=NetDisk-Setup-{#NetDiskVersion}
WizardStyle=modern

[Tasks]
Name: startup; Description: "Start NetDisk with Windows (all users)"; Flags: unchecked

[Files]
Source: "{#WinFspMsi}"; DestName: "winfsp.msi"; Flags: dontcopy
Source: "{#NetDiskExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

; [Icons] handles uninstall. Also remove a previous shortcut when upgrading without startup.
[InstallDelete]
Type: files; Name: "{commonstartup}\NetDisk.lnk"; Tasks: not startup

[Icons]
Name: "{commonprograms}\NetDisk"; Filename: "{app}\netdisk.exe"
Name: "{commonstartup}\NetDisk"; Filename: "{app}\netdisk.exe"; Parameters: "--background"; Tasks: startup

[Code]
var
  WinFspNeedsRestart: Boolean;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ExitCode: Integer;
begin
  Result := '';
  { HKLM32 selects WOW6432Node even in 64-bit install mode. }
  if RegValueExists(HKLM32, 'SOFTWARE\WinFsp', 'InstallDir') or
     RegValueExists(HKLM64, 'SOFTWARE\WinFsp', 'InstallDir') then
    Exit;

  { WinFsp is a shared prerequisite with its own uninstaller. }
  ExtractTemporaryFile('winfsp.msi');
  if not Exec(ExpandConstant('{sys}\msiexec.exe'),
      ExpandConstant('/i "{tmp}\winfsp.msi" /qn /norestart'), '',
      SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := 'Cannot start Windows Installer: ' + SysErrorMessage(ExitCode)
  else if ExitCode = 3010 then
    WinFspNeedsRestart := True
  else if ExitCode <> 0 then
    Result := Format('WinFsp installation failed (exit code %d).', [ExitCode]);
end;

function NeedRestart: Boolean;
begin
  Result := WinFspNeedsRestart;
end;
