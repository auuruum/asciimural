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
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  EnvKey = 'Environment';
  CliPathKey = 'Software\asciimural\CliPath';
  CurrentUser = -2147483647;  { HKEY_CURRENT_USER, sign-extended as by Windows }
  MenuLink = '{userprograms}\asciimural.lnk';
  DesktopLink = '{userdesktop}\asciimural.lnk';

  Repair = 'Upgrade incomplete. Close asciimural and any open files, then run Setup again to repair this installation.';

type
  TPositions = array of Integer;

var
  Upgrading, Replacing, Complete: Boolean;
  { Uninstall: asciimural.exe is gone, so nothing can be run or stopped. }
  Missing: Boolean;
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

function ApiGetFileAttributes(Name: String): LongInt;
  external 'GetFileAttributesW@kernel32.dll stdcall';

{ Gone for certain: Windows reports the name as not found in an ordinary
  folder. Access errors and redirected (reparse point) folders are not. }
function ExeGone: Boolean;
var
  Attributes: LongInt;
begin
  Result := False;
  Attributes := ApiGetFileAttributes(ExpandConstant('{app}'));
  if (Attributes = -1) or ((Attributes and $10) = 0) or
     ((Attributes and $400) <> 0) then exit;  { not an ordinary directory }
  if ApiGetFileAttributes(AppExe) <> -1 then exit;  { INVALID_FILE_ATTRIBUTES }
  Result := DLLGetLastError = 2;  { ERROR_FILE_NOT_FOUND }
end;

{ What is installed as asciimural.exe now: 0 this build, 1 nothing,
  2 anything else (another build, a folder or a link), 3 unreadable. }
function InstalledExe: Integer;
var
  Entry: TFindRec;
begin
  Result := 1;
  if ExeGone then exit;
  Result := 3;
  if not FindFirst(AppExe, Entry) then exit;
  try
    Result := 2;
    if (Entry.Attributes and $410) <> 0 then exit;  { reparse point or directory }
  finally
    FindClose(Entry);
  end;
  Result := 3;
  try
    if CompareText(GetSHA256OfFile(AppExe), '{#BinaryHash}') = 0 then Result := 0
    else Result := 2;
  except
    Log(GetExceptionMessage);
  end;
end;

{ Decide before changing anything. Inno's log, also one kept from an older
  build, deletes the installed name whatever it holds: never continue past
  a file that isn't this build. }
procedure CheckThisCopy;
var
  State: Integer;
begin
  repeat
    State := InstalledExe;
    if FileOrDirExists(ExpandConstant('{app}\portable.flag')) then
      RetryOrAbort('This folder has portable.flag. Remove it to uninstall the installed copy.')
    else if State = 0 then
      exit
    else if State = 1 then begin
      Missing := True;
      exit;
    end else if State = 2 then
      RetryOrAbort('asciimural.exe in ' + ExpandConstant('{app}') +
        ' is not the build this uninstaller installed, so it was not run or removed. ' +
        'Move it out of the folder to keep it, or run Setup to repair, then uninstall again.')
    else
      RetryOrAbort('Cannot read asciimural.exe or its folder. Close any open handles to it ' +
        'and check the folder is not redirected, then try again.');
  until False;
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

{ Without the executable, uninstall applies its ownership rules itself,
  under the same session mutexes as Settings, the tray and the CLI. Any
  value they wouldn't accept as theirs stays untouched. }
function ApiCreateMutex(Attributes: DWORD_PTR; InitialOwner: DWORD; Name: String): THandle;
  external 'CreateMutexW@kernel32.dll stdcall';
function ApiWaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function ApiReleaseMutex(Handle: THandle): DWORD;
  external 'ReleaseMutex@kernel32.dll stdcall';
function ApiCloseHandle(Handle: THandle): DWORD;
  external 'CloseHandle@kernel32.dll stdcall';
function ApiRegOpenKeyEx(Key: INT_PTR; SubKey: String; Options, Access: DWORD;
  var Opened: INT_PTR): LongInt;
  external 'RegOpenKeyExW@advapi32.dll stdcall';
function ApiRegQueryValueEx(Key: INT_PTR; Name: String; Reserved: DWORD_PTR;
  var ValueType: DWORD; Data: DWORD_PTR; var Size: DWORD): LongInt;
  external 'RegQueryValueExW@advapi32.dll stdcall';
function ApiRegCloseKey(Key: INT_PTR): LongInt;
  external 'RegCloseKey@advapi32.dll stdcall';
function ApiExpandEnvironmentStrings(Source, Dest: String; Size: DWORD): DWORD;
  external 'ExpandEnvironmentStringsW@kernel32.dll stdcall';
function ApiSendMessageTimeout(Window: HWND; Message: UINT; Extra: WPARAM; Area: String;
  Flags, Timeout: UINT; var Answer: DWORD_PTR): LRESULT;
  external 'SendMessageTimeoutW@user32.dll stdcall';

{ Mutation::lock: wait up to a second for the named session mutex. }
function LockMutex(Name: String; var Mutex: THandle): Boolean;
var
  Code: DWORD;
begin
  Result := False;
  Mutex := ApiCreateMutex(0, 0, Name);
  if Mutex = 0 then exit;
  Code := ApiWaitForSingleObject(Mutex, 1000);
  Result := (Code = 0) or (Code = $80);  { WAIT_OBJECT_0, WAIT_ABANDONED }
  if not Result then ApiCloseHandle(Mutex);
end;

procedure UnlockMutex(Mutex: THandle);
begin
  ApiReleaseMutex(Mutex);
  ApiCloseHandle(Mutex);
end;

function ValidUtf16(S: String): Boolean;
var
  I, C: Integer;
begin
  Result := False;
  I := 1;
  while I <= Length(S) do begin
    C := Ord(S[I]);
    if (C >= $DC00) and (C <= $DFFF) then exit;
    if (C >= $D800) and (C <= $DBFF) then begin
      if (I = Length(S)) or (Ord(S[I + 1]) < $DC00) or (Ord(S[I + 1]) > $DFFF) then exit;
      I := I + 1;
    end;
    I := I + 1;
  end;
  Result := True;
end;

{ A per-user string value as the executable reads it: REG_SZ (or, when
  allowed, REG_EXPAND_SZ), at most 1 MiB of valid UTF-16 and at most one
  terminator. Size is the stored size in bytes. }
function ReadText(SubKey, Name: String; AllowExpand: Boolean; var Data: String;
  var Expand: Boolean; var Size: DWORD): Boolean;
var
  Key: INT_PTR;
  ValueType: DWORD;
  Found: Boolean;
begin
  Result := False;
  if ApiRegOpenKeyEx(CurrentUser, SubKey, 0, $0001, Key) <> 0 then exit;  { KEY_QUERY_VALUE }
  try
    Found := ApiRegQueryValueEx(Key, Name, 0, ValueType, 0, Size) = 0;
  finally
    ApiRegCloseKey(Key);
  end;
  if not Found or ((ValueType <> 1) and not (AllowExpand and (ValueType = 2))) or
     (Size > 1048576) or (Size mod 2 <> 0) or
     not RegQueryStringValue(HKCU, SubKey, Name, Data) or (Pos(#0, Data) <> 0) or
     ((Size <> Length(Data) * 2) and (Size <> Length(Data) * 2 + 2)) or
     not ValidUtf16(Data) then exit;
  Expand := ValueType = 2;
  Result := True;
end;

function ExpandEnv(S: String): String;
var
  Buffer: String;
  Needed: DWORD;
begin
  SetLength(Buffer, Length(S) + 1);
  repeat
    Needed := ApiExpandEnvironmentStrings(S, Buffer, Length(Buffer));
    if Needed = 0 then begin
      Result := S;
      exit;
    end;
    if Needed <= Length(Buffer) then begin
      Result := Copy(Buffer, 1, Needed - 1);
      exit;
    end;
    SetLength(Buffer, Needed);
  until False;
end;

function Utf8Length(S: String): Integer;
var
  I, C: Integer;
begin
  Result := 0;
  for I := 1 to Length(S) do begin
    C := Ord(S[I]);
    if C < $80 then Result := Result + 1
    else if C < $800 then Result := Result + 2
    else if (C >= $D800) and (C <= $DFFF) then Result := Result + 2  { half of 4 }
    else Result := Result + 3;
  end;
end;

{ windows_path::key }
function PathKey(S: String): String;
begin
  StringChangeEx(S, '"', '', True);
  StringChangeEx(S, '/', '\', True);
  while (Copy(S, Length(S), 1) = '\') and (Utf8Length(S) > 3) do
    SetLength(S, Length(S) - 1);
  Result := AnsiLowercase(S);
end;

{ windows_path::segments: split at ; outside double quotes. Segment I is
  Entries[Starts[I] .. Ends[I] - 1]. }
procedure SplitPath(Entries: String; var Starts, Ends: TPositions);
var
  I, N, Start: Integer;
  Quoted: Boolean;
begin
  N := 0;
  Start := 1;
  Quoted := False;
  SetArrayLength(Starts, Length(Entries) + 1);
  SetArrayLength(Ends, Length(Entries) + 1);
  for I := 1 to Length(Entries) do
    if Entries[I] = '"' then
      Quoted := not Quoted
    else if (Entries[I] = ';') and not Quoted then begin
      Starts[N] := Start;
      Ends[N] := I;
      N := N + 1;
      Start := I + 1;
    end;
  Starts[N] := Start;
  Ends[N] := Length(Entries) + 1;
  SetArrayLength(Starts, N + 1);
  SetArrayLength(Ends, N + 1);
end;

{ WindowsCli::remove_current under its mutex: remove the recorded segment
  only if it is this folder, listed exactly once, with no other entry that
  expands to it. Returns False only if a write failed. }
function RemoveOwnedPathOnce: Boolean;
var
  Segment, Entries, Part, Want, Left: String;
  Expand, Ignored: Boolean;
  Size: DWORD;
  Flag: Cardinal;
  Starts, Ends: TPositions;
  I, Found, Exact, Similar: Integer;
  Answer: DWORD_PTR;
begin
  Result := True;
  if not ReadText(CliPathKey, 'Segment', False, Segment, Ignored, Size) or
     not ReadText(EnvKey, 'Path', True, Entries, Expand, Size) or
     (PathKey(Segment) <> PathKey(ExpandConstant('{app}'))) then exit;
  Want := PathKey(ExpandEnv(Segment));
  SplitPath(Entries, Starts, Ends);
  Found := -1;
  Exact := 0;
  Similar := 0;
  for I := 0 to GetArrayLength(Starts) - 1 do begin
    Part := Copy(Entries, Starts[I], Ends[I] - Starts[I]);
    if Part = Segment then begin
      Exact := Exact + 1;
      if Found < 0 then Found := I;
    end;
    if (Part <> '') and (PathKey(ExpandEnv(Part)) = Want) then Similar := Similar + 1;
  end;
  if (Exact <> 1) or (Similar <> 1) then exit;
  { windows_path::remove: the segment and one separator next to it. }
  if Starts[Found] > 1 then
    Left := Copy(Entries, 1, Starts[Found] - 2) + Copy(Entries, Ends[Found], Length(Entries))
  else if Ends[Found] <= Length(Entries) then
    Left := Copy(Entries, Ends[Found] + 1, Length(Entries))
  else
    Left := '';
  Result := False;
  if (Left = '') and RegQueryDWordValue(HKCU, CliPathKey, 'Created', Flag) and (Flag <> 0) then begin
    if not RegDeleteValue(HKCU, EnvKey, 'Path') then exit;
  end else if Expand then begin
    if not RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Left) then exit;
  end else if not RegWriteStringValue(HKCU, EnvKey, 'Path', Left) then
    exit;
  if not RegDeleteValue(HKCU, CliPathKey, 'Segment') then exit;
  RegDeleteValue(HKCU, CliPathKey, 'Created');
  RegDeleteKeyIfEmpty(HKCU, CliPathKey);
  ApiSendMessageTimeout($FFFF, $1A, 0, 'Environment', 2, 1000, Answer);  { WM_SETTINGCHANGE }
  Result := True;
end;

procedure RemoveOwnedPath;
var
  Value: String;
  Mutex: THandle;
begin
  if not RegQueryStringValue(HKCU, Receipt, 'path', Value) or (Value <> 'check') then exit;
  while not LockMutex('Local\asciimural-cli-path', Mutex) do
    RetryOrAbort('The terminal command is being changed elsewhere. Close asciimural Settings and try again.');
  try
    while not RemoveOwnedPathOnce do
      RetryOrAbort('Cannot update your user PATH. Check access and try again.');
  finally
    UnlockMutex(Mutex);
  end;
end;

{ RunStore::read and WindowsStartup::state: only this copy's own, exact
  REG_SZ command is On. }
function OwnLoginCommand: Boolean;
var
  Value: String;
  Expand: Boolean;
  Size: DWORD;
begin
  Result := ReadText(RunKey, 'asciimural', False, Value, Expand, Size) and
    (Size = Length(Value) * 2 + 2) and (Size <= 1024) and
    (Value = '"' + AppExe + '" daemon --login');
end;

procedure RemoveOwnedLogin;
var
  Value: String;
  Mutex: THandle;
begin
  if not RegQueryStringValue(HKCU, Receipt, 'login', Value) or (Value <> 'check') then exit;
  while not LockMutex('Local\asciimural-login-startup', Mutex) do
    RetryOrAbort('Start at login is being changed elsewhere. Close asciimural Settings and try again.');
  try
    while OwnLoginCommand and not RegDeleteValue(HKCU, RunKey, 'asciimural') do
      RetryOrAbort('Cannot remove start at login. Check access and try again.');
  finally
    UnlockMutex(Mutex);
  end;
end;

{ Uninstall without the executable: nothing is run, installed data is
  kept, and integrations are removed only where the rules above prove them
  this copy's. }
procedure UninstallWithoutExe;
var
  Notice: String;
begin
  if ExpandConstant('{param:REMOVEINSTALLEDDATA|0}') = '1' then begin
    Notice := 'asciimural.exe is missing, so installed data cannot be removed safely. ' +
      'Run Setup to repair, then uninstall again.';
    Log(Notice);
    if not UninstallSilent then MsgBox(Notice, mbError, MB_OK);
    Abort;
  end;
  Notice := 'asciimural.exe is missing, so uninstall will run nothing and keep your settings ' +
    'and wallpapers. It removes only the shortcuts, start at login and PATH entry it can prove ' +
    'are this copy''s. To remove everything, cancel and run Setup to repair first.';
  if not UninstallSilent and
     (MsgBox(Notice + #13#10#13#10 + 'Uninstall anyway?', mbConfirmation,
             MB_YESNO or MB_DEFBUTTON2) <> IDYES) then
    Abort;
  Log(Notice);
  RemoveOwnedPath;
  RemoveOwnedLogin;
  RemoveShortcut('startmenu', MenuLink);
  RemoveShortcut('desktop', DesktopLink);
  { Inno deletes the installed name next: never hand it a file that
    appeared meanwhile. }
  while InstalledExe <> 1 do
    RetryOrAbort('A file named asciimural.exe appeared in ' + ExpandConstant('{app}') +
      ' during uninstall, so it was not removed. Move it out of the folder and retry.');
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
  CheckThisCopy;
  if Missing then begin
    UninstallWithoutExe;
    exit;
  end;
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
