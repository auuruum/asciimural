; Inno Setup 7.1.1. Build with build-installer.ps1.
#define Identity "asciimural.windows.x64"
[Setup]
AppId={#Identity}
AppName=asciimural
AppVersion={#Revision}
AppVerName=asciimural test build {#Revision}
SetupArchitecture=x64
ArchitecturesAllowed=x64os
MinVersion=10.0.17763
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\asciimural
DisableDirPage=no
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\asciimural.exe
OutputBaseFilename=asciimural-windows-x86_64-{#Revision}-setup
SetupMutex=Local\{#Identity}.setup
CloseApplications=no
RestartApplications=no
WizardStyle=modern

[Tasks]
Name: startmenu; Description: "Create a Start menu shortcut"
Name: desktop; Description: "Create a desktop shortcut"; Flags: unchecked
Name: path; Description: "Add this folder to my user PATH for new terminals"
Name: login; Description: "Start the wallpaper daemon at login"; Flags: unchecked

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "asciimural.exe"; Flags: onlyifdoesntexist
Source: "{#BuildDir}\REVISION"; DestDir: "{app}"; Flags: onlyifdoesntexist
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: onlyifdoesntexist
Source: "..\..\assets\fonts\Inter-OFL.txt"; DestDir: "{app}"; Flags: onlyifdoesntexist
Source: "..\..\assets\fonts\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: onlyifdoesntexist

[Code]
const
  Receipt = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Identity}_is1';
  MenuLink = '{userprograms}\asciimural.lnk';
  DesktopLink = '{userdesktop}\asciimural.lnk';

function AppExe: String;
begin
  Result := ExpandConstant('{app}\asciimural.exe');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Entry: TFindRec;
begin
  { Do not fall through to Inno's non-transactional replacement path.
    Manual upgrades and recovery belong to #48. }
  Result := 'asciimural is already installed. Uninstall it first, keeping your data.';
  if RegKeyExists(HKCU, Receipt) then exit;
  Result := 'Choose a new or empty folder, not a portable copy or another installation.';
  if FileOrDirExists(ExpandConstant('{app}\portable.flag')) then exit;
  if DirExists(ExpandConstant('{app}')) then begin
    if not FindFirst(ExpandConstant('{app}\*'), Entry) then exit;
    try
      repeat
        if (Entry.Name <> '.') and (Entry.Name <> '..') then exit;
      until not FindNext(Entry);
    finally
      FindClose(Entry);
    end;
  end;
  Result := '';
end;

function VerifiedCopy: Boolean;
begin
  Result := False;
  try
    if FileOrDirExists(ExpandConstant('{app}\portable.flag')) then exit;
    Result := CompareText(GetSHA256OfFile(AppExe), '{#BinaryHash}') = 0;
  except
    Log(GetExceptionMessage);
  end;
end;

function InstallerAction(Args: String): Integer;
begin
  Result := -1;
  if not VerifiedCopy then exit;
  if not Exec(AppExe, 'installer ' + Args, ExpandConstant('{app}'), SW_HIDE,
              ewWaitUntilTerminated, Result) then Result := -1;
  Log(Format('installer %s: %d', [Args, Result]));
end;

procedure Warn(What: String);
begin
  Log(What);
  SuppressibleMsgBox(What, mbInformation, MB_OK, IDOK);
end;

procedure Integrate(Task: String);
var
  Args: String;
  Code: Integer;
begin
  Args := 'setup-' + Task;
  if WizardIsTaskSelected(Task) then Args := Args + ' --enable';
  Code := InstallerAction(Args);
  if Code = 10 then exit;  { Already present: never claim it. }
  { Also clean up entries enabled later through Settings or the tray.
    The executable rechecks actual ownership before mutation. }
  if not RegWriteStringValue(HKCU, Receipt, Task, 'check') then
    Warn('Could not record ' + Task + ' ownership. Review Settings before uninstalling.');
  if Code <> 0 then
    Warn('Installed, but could not configure ' + Task + '. Check Settings for conflicts or Windows restrictions.');
end;

procedure AddShortcut(Task, Name: String);
var
  Temp, Hash: String;
begin
  if not WizardIsTaskSelected(Task) then exit;
  Name := ExpandConstant(Name);
  try
    { Publish without overwriting even a shortcut created during Setup. }
    Temp := CreateShellLink(ExpandConstant('{tmp}\') + Task + '.lnk',
      'asciimural', AppExe, '', ExpandConstant('{app}'), '', 0, SW_SHOWNORMAL);
    Hash := GetSHA256OfFile(Temp);
    if not CopyFile(Temp, Name, True) then begin
      Warn('Shortcut not created. Check for an existing file at ' + Name);
      exit;
    end;
    if not RegWriteStringValue(HKCU, Receipt, Task, Hash) then
      Warn('Could not record shortcut ownership. Remove manually: ' + Name);
  except
    Warn('Shortcut not created: ' + GetExceptionMessage);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then exit;
  if not VerifiedCopy then begin
    Warn('Installed executable changed or portable.flag found. No integration was attempted.');
    exit;
  end;
  Integrate('path');
  Integrate('login');
  AddShortcut('startmenu', MenuLink);
  AddShortcut('desktop', DesktopLink);
end;

procedure RetryOrAbort(Reason: String);
begin
  Log(Reason);
  if UninstallSilent then Abort;
  if MsgBox(Reason, mbError, MB_RETRYCANCEL) <> IDRETRY then Abort;
end;

function Unlocked(Name: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  try
    Stream := TFileStream.Create(Name, $0012);  { fmOpenReadWrite or fmShareExclusive }
    Stream.Free;
    Result := True;
  except
    Log(GetExceptionMessage);
  end;
end;

procedure StopThisCopy;
var
  Attempt: Integer;
begin
  repeat
    if InstallerAction('stop') <> 0 then
      RetryOrAbort('Cannot verify or stop asciimural.exe. Close locks, restore this build and check for portable.flag.')
    else begin
      for Attempt := 1 to 50 do begin
        if Unlocked(AppExe) then exit;
        Sleep(100);
      end;
      RetryOrAbort('asciimural.exe is still in use. Close this installation and any open handles.');
    end;
  until False;
end;

procedure RemoveIntegration(Task: String);
var
  Value: String;
begin
  if RegQueryStringValue(HKCU, Receipt, Task, Value) and (Value = 'check') then
    while InstallerAction('remove-' + Task) <> 0 do
      RetryOrAbort('Cannot check or remove ' + Task + '. Check access and try again.');
end;

procedure RemoveShortcut(Task, Name: String);
var
  Hash: String;
begin
  Name := ExpandConstant(Name);
  if not RegQueryStringValue(HKCU, Receipt, Task, Hash) then exit;
  while FileExists(Name) do begin
    if Unlocked(Name) then begin
      if GetSHA256OfFile(Name) <> Hash then exit;
      if DeleteFile(Name) then exit;
    end;
    RetryOrAbort('Close the locked shortcut: ' + Name);
  end;
end;

function DeleteDataRequested: Boolean;
begin
  Result := ExpandConstant('{param:REMOVEINSTALLEDDATA|0}') = '1';
  if not Result and not UninstallSilent then
    Result := MsgBox('Also delete installed settings and library wallpapers? ' +
      'Choose No to keep them for a future installation.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { After confirmation, before Inno removes any files or registry values.
    Abort here leaves the uninstaller available for another attempt. }
  if CurUninstallStep <> usUninstall then exit;
  StopThisCopy;
  RemoveIntegration('path');
  RemoveIntegration('login');
  RemoveShortcut('startmenu', MenuLink);
  RemoveShortcut('desktop', DesktopLink);
  if DeleteDataRequested then
    while InstallerAction('delete-installed-data') <> 0 do
      RetryOrAbort('Cannot safely remove all installed data. Check for locks or redirected folders, or uninstall again keeping data.');
  while not VerifiedCopy or not DeleteFile(AppExe) do
    RetryOrAbort('Close any remaining handles to asciimural.exe and verify this build.');
end;
