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
DisableDirPage=auto
UsePreviousAppDir=yes
UsePreviousTasks=yes
; Normal Inno log append, but never let re-registration delete the key
; containing our integration receipts and the user's original choices.
UninstallLogMode=append
CreateUninstallRegKey=FreshInstall
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\asciimural.exe
OutputBaseFilename=asciimural-windows-x86_64-{#Revision}-setup
SetupMutex=Local\{#Identity}.setup
CloseApplications=no
; Even /CLOSEAPPLICATIONS must not hand file owners to Restart Manager.
CloseApplicationsFilterExcludes=*
RestartApplications=no
WizardStyle=modern

[Tasks]
Name: startmenu; Description: "Create a Start menu shortcut"
Name: desktop; Description: "Create a desktop shortcut"; Flags: unchecked
Name: path; Description: "Add this folder to my user PATH for new terminals"
Name: login; Description: "Start the wallpaper daemon at login"; Flags: unchecked

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "asciimural.exe"; Flags: onlyifdoesntexist; Check: FreshInstall
Source: "{#BuildDir}\REVISION"; DestDir: "{app}"; Flags: onlyifdoesntexist; Check: FreshInstall
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: onlyifdoesntexist; Check: FreshInstall
Source: "..\..\assets\fonts\Inter-OFL.txt"; DestDir: "{app}"; Flags: onlyifdoesntexist; Check: FreshInstall
Source: "..\..\assets\fonts\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: onlyifdoesntexist; Check: FreshInstall

#ifdef TestFailures
Source: "{#Binary}"; DestDir: "{app}"; DestName: "asciimural.exe"; Flags: ignoreversion; Check: not FreshInstall; AfterInstall: LockAfterReplacement
#else
Source: "{#Binary}"; DestDir: "{app}"; DestName: "asciimural.exe"; Flags: ignoreversion; Check: not FreshInstall
#endif
Source: "{#BuildDir}\REVISION"; DestDir: "{app}"; Flags: ignoreversion; Check: not FreshInstall
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion; Check: not FreshInstall
Source: "..\..\assets\fonts\Inter-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion; Check: not FreshInstall
Source: "..\..\assets\fonts\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion; Check: not FreshInstall

[Code]
const
  Receipt = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Identity}_is1';
  MenuLink = '{userprograms}\asciimural.lnk';
  DesktopLink = '{userdesktop}\asciimural.lnk';

  Repair = 'Upgrade incomplete. Close asciimural and any open files, then run Setup again to repair this installation.';

var
  Upgrading, Replacing, Complete: Boolean;
  PreviousUninstaller: String;
#ifdef TestFailures
  RevisionLock: TFileStream;
#endif

function InitializeSetup: Boolean;
begin
  Upgrading := RegKeyExists(HKCU, Receipt);
  Result := True;
end;

function FreshInstall: Boolean;
begin
  Result := not Upgrading;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := Upgrading and ((PageID = wpSelectTasks) or
    ((PageID = wpFinished) and not Complete));
end;

function UpdateReadyMemo(Space, NewLine, UserInfo, Directory, SetupType,
  Components, Group, Tasks: String): String;
begin
  if Upgrading then
    Result := 'Update or repair asciimural in:' + NewLine + Space + ExpandConstant('{app}') +
      NewLine + NewLine + 'Setup will ask this copy to close. Settings, wallpapers, shortcuts, ' +
      'PATH and login choices will stay as they are. If interrupted, run Setup again to repair.'
  else
    Result := Directory + NewLine + NewLine + Tasks;
end;

function AppExe: String;
begin
  Result := ExpandConstant('{app}\asciimural.exe');
end;

function RegisteredHere: Boolean;
var
  Folder, Location, Command, Name: String;
begin
  Result := False;
  if not RegQueryStringValue(HKCU, Receipt, 'Inno Setup: App Path', Folder) or
     (Folder <> ExpandConstant('{app}')) then exit;
  if not RegQueryStringValue(HKCU, Receipt, 'InstallLocation', Location) or
     (Location <> AddBackslash(Folder)) then exit;
  if not RegQueryStringValue(HKCU, Receipt, 'UninstallString', Command) then exit;
  Name := RemoveQuotes(Command);
  if (ExtractFileDir(Name) <> Folder) or (Command <> '"' + Name + '"') then exit;
  if (PreviousUninstaller <> '') and (PreviousUninstaller <> Name) then exit;
  PreviousUninstaller := Name;
  Name := ExtractFileName(Name);
  Result := (Length(Name) = 12) and (Copy(Name, 1, 5) = 'unins') and
    (Copy(Name, 9, 4) = '.exe') and (StrToIntDef(Copy(Name, 6, 3), -1) >= 0);
end;

function EmptyDestination: Boolean;
var
  Entry: TFindRec;
begin
  Result := False;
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
  Result := True;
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

function Replaceable(Name: String): Boolean;
var
  Entry: TFindRec;
begin
  Result := not FileOrDirExists(Name);
  if Result then exit;  { A previous attempt may have removed it. }
  Result := False;
  if not FindFirst(Name, Entry) then exit;
  try
    if (Entry.Attributes and $410) <> 0 then exit;  { reparse point or directory }
  finally
    FindClose(Entry);
  end;
  Result := Unlocked(Name);
end;

function PrepareUpgrade: String;
var
  Helper: String;
  Code, Attempt: Integer;
begin
  Result := 'Run Setup without /DIR to update the registered installation. Check its uninstall entry.';
  if not RegisteredHere then exit;

  { ExtractTemporaryFile verifies each embedded checksum. Do this for the
    entire payload before signalling either role or replacing any file. }
  Result := 'Cannot verify the incoming files. Check free space and download Setup again.';
  try
    ExtractTemporaryFile('asciimural.exe');
    ExtractTemporaryFile('REVISION');
    ExtractTemporaryFile('LICENSE');
    ExtractTemporaryFile('Inter-OFL.txt');
    ExtractTemporaryFile('JetBrainsMono-OFL.txt');
    Helper := ExpandConstant('{tmp}\asciimural.exe');
#ifdef TestFailures
    if ExpandConstant('{param:FAULT|}') = 'invalid' then begin
      Log('Test: invalid payload');
      if not SaveStringToFile(Helper, 'invalid', False) then exit;
    end;
#endif
    if CompareText(GetSHA256OfFile(Helper), '{#BinaryHash}') <> 0 then exit;
  except
    Log(GetExceptionMessage);
    exit;
  end;

  Result := 'Close locks on the installation and uninstaller, then retry Setup.';
  if not Replaceable(PreviousUninstaller) or
     not Replaceable(ChangeFileExt(PreviousUninstaller, '.dat')) or
     not Replaceable(ExpandConstant('{app}\REVISION')) or
     not Replaceable(ExpandConstant('{app}\LICENSE')) or
     not Replaceable(ExpandConstant('{app}\Inter-OFL.txt')) or
     not Replaceable(ExpandConstant('{app}\JetBrainsMono-OFL.txt')) then exit;

  Result := 'Cannot stop this installation. Check its location, locks and portable.flag, then retry Setup.';
  if not Exec(Helper, 'installer stop-for-upgrade "' + ExpandConstant('{app}') + '"',
              ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, Code) then exit;
  if Code <> 0 then exit;
  for Attempt := 1 to 50 do begin
    if Replaceable(AppExe) then begin
      if RegisteredHere and not FileOrDirExists(ExpandConstant('{app}\portable.flag')) then
        Result := '';
      exit;
    end;
    Sleep(100);
  end;
  Result := 'asciimural.exe is busy. Close this copy and any open handles, then retry Setup.';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := 'Never install into a portable copy. Check for portable.flag.';
  if FileOrDirExists(ExpandConstant('{app}\portable.flag')) then exit;
  if Upgrading then
    Result := PrepareUpgrade
  else if RegKeyExists(HKCU, Receipt) or not EmptyDestination then
    Result := 'Choose a new or empty folder, or restart Setup to upgrade an existing installation.'
  else
    Result := '';
end;

#ifdef TestFailures
procedure LockAfterReplacement;
begin
  if ExpandConstant('{param:FAULT|}') <> 'after' then exit;
  if CompareText(GetSHA256OfFile(AppExe), '{#BinaryHash}') <> 0 then exit;
  RevisionLock := TFileStream.Create(ExpandConstant('{app}\REVISION'), $0012);
  Log('Test: locked REVISION after replacing executable');
end;
#endif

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

function InstalledFileMatches(Name: String): Boolean;
begin
  Result := GetSHA256OfFile(ExpandConstant('{app}\') + Name) =
            GetSHA256OfFile(ExpandConstant('{tmp}\') + Name);
end;

function FinishUpgrade: Boolean;
var
  Command, OldVersion, Display: String;
begin
  Result := False;
  if not VerifiedCopy or not RegisteredHere or
     not InstalledFileMatches('REVISION') or not InstalledFileMatches('LICENSE') or
     not InstalledFileMatches('Inter-OFL.txt') or
     not InstalledFileMatches('JetBrainsMono-OFL.txt') then exit;

  { Inno normally appends to the original log. If it couldn't reuse a
    damaged log, point Apps at the actual new uninstaller instead. }
  Command := ExpandConstant('{uninstallexe}');
  if not FileExists(Command) or not FileExists(ChangeFileExt(Command, '.dat')) then exit;
  if Command <> PreviousUninstaller then begin
    Command := '"' + Command + '"';
    if not RegWriteStringValue(HKCU, Receipt, 'QuietUninstallString', Command + ' /SILENT') or
       not RegWriteStringValue(HKCU, Receipt, 'UninstallString', Command) then exit;
  end;
  if RegQueryStringValue(HKCU, Receipt, 'DisplayVersion', OldVersion) and
     RegQueryStringValue(HKCU, Receipt, 'DisplayName', Display) and
     (Display = 'asciimural test build ' + OldVersion) then
    if not RegWriteStringValue(HKCU, Receipt, 'DisplayName', 'asciimural test build {#Revision}') then exit;
  Result := RegWriteStringValue(HKCU, Receipt, 'DisplayVersion', '{#Revision}');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if Upgrading then begin
    if CurStep = ssInstall then begin
#ifdef TestFailures
      if ExpandConstant('{param:FAULT|}') = 'cancel' then begin
        Log('Test: cancel before replacement');
        Abort;
      end;
#endif
      Replacing := True;
    end;
    if CurStep = ssPostInstall then begin
      try
#ifdef TestFailures
        if ExpandConstant('{param:FAULT|}') = 'verify' then
          DeleteFile(ExpandConstant('{tmp}\REVISION'));
#endif
        Complete := FinishUpgrade;
      except
        Log(GetExceptionMessage);
      end;
    end;
    exit;
  end;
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

{ ssPostInstall exceptions don't fail Setup. Report a verification failure
  explicitly, and also explain repair after Inno's own errors or cancellation. }
function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if Upgrading and not Complete then Result := 9;
end;

procedure DeinitializeSetup;
begin
#ifdef TestFailures
  if RevisionLock <> nil then RevisionLock.Free;
#endif
  if Replacing and not Complete then begin
    Log(Repair);
    if not WizardSilent then MsgBox(Repair, mbError, MB_OK);
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := not CheckForMutexes('Local\{#Identity}.setup') and
    RegisteredHere and (PreviousUninstaller = ExpandConstant('{uninstallexe}'));
  if not Result then
    SuppressibleMsgBox('Close Setup and uninstall the registered copy from Windows Settings.', mbError, MB_OK, IDOK);
end;

procedure RetryOrAbort(Reason: String);
begin
  Log(Reason);
  if UninstallSilent then Abort;
  if MsgBox(Reason, mbError, MB_RETRYCANCEL) <> IDRETRY then Abort;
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
  { A new log after damage lacks the original uninstall-key deletion record. }
  if CurUninstallStep = usPostUninstall then begin
    if RegisteredHere and (PreviousUninstaller = ExpandConstant('{uninstallexe}')) then
      if not RegDeleteKeyIncludingSubkeys(HKCU, Receipt) then
        Warn('Could not remove the Windows Apps entry.');
    exit;
  end;
  { Abort before removal leaves the uninstaller available for another attempt. }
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
