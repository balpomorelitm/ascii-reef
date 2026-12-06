; ASCII Reef installer.
; build.ps1 compiles this after the release build:
;   ISCC /DAppVersion=1.0.0 /O..\dist installer\AsciiReef.iss
; It expects dist\AsciiReef.scr (x64) and dist\AsciiReef-arm64.scr.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6C5B1E0A-8F7D-4E5B-9B2C-4F1D7A3E9A21}
AppName=ASCII Reef
AppVersion={#AppVersion}
AppVerName=ASCII Reef {#AppVersion}
AppPublisher=SysAdminDoc
AppCopyright=Copyright (c) 2026 SysAdminDoc and a0s. MIT License.
AppPublisherURL=https://github.com/SysAdminDoc/ascii-reef
AppSupportURL=https://github.com/SysAdminDoc/ascii-reef/issues
AppUpdatesURL=https://github.com/SysAdminDoc/ascii-reef/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName=ASCII Reef
VersionInfoDescription=ASCII Reef setup
; Windows looks for screen savers in System32, so this needs admin rights.
PrivilegesRequired=admin
; x64 PCs, and ARM64 PCs, which get their own native build
ArchitecturesAllowed=x64compatible or arm64
ArchitecturesInstallIn64BitMode=x64compatible or arm64
MinVersion=10.0
; The screen saver goes into System32. The same program goes into Program
; Files as AsciiReef.exe for the live wallpaper (Windows starts a .scr with
; /S, so only an .exe can start with Windows), next to the uninstaller.
; Older versions kept just the uninstaller in this same folder.
DefaultDirName={autopf}\ASCII Reef
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=yes
WizardStyle=modern dark
SetupIconFile=..\res\AsciiReef.ico
UninstallDisplayIcon={sys}\AsciiReef.scr
UninstallDisplayName=ASCII Reef
OutputBaseFilename=AsciiReef-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
LicenseFile=..\LICENSE
; The settings and the log live under the user's own profile.
UsedUserAreasWarning=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\dist\AsciiReef.scr"; DestDir: "{sys}"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: not IsArm64
Source: "..\dist\AsciiReef-arm64.scr"; DestDir: "{sys}"; DestName: "AsciiReef.scr"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: IsArm64
Source: "..\dist\AsciiReef.scr"; DestDir: "{app}"; DestName: "AsciiReef.exe"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: not IsArm64
Source: "..\dist\AsciiReef-arm64.scr"; DestDir: "{app}"; DestName: "AsciiReef.exe"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: IsArm64
Source: "..\NOTICE"; DestDir: "{app}"; DestName: "NOTICE.txt"; Flags: ignoreversion
Source: "..\assets\hand-tracking\LICENSE"; DestDir: "{app}"; DestName: "Hand-Tracking-LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ASCII Reef wallpaper"; Filename: "{app}\AsciiReef.exe"; Parameters: "/wallpaper"; Comment: "Puts the reef behind your desktop icons"

[Registry]
; removes the settings on uninstall; never creates the key
Root: HKCU; Subkey: "Software\AsciiReef"; Flags: uninsdeletekey dontcreatekey

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\AsciiReef"

[Run]
; A wallpaper Setup closed to replace its file comes back afterwards, from
; the same program file it ran before.
Filename: "{code:WallpaperProgram}"; Parameters: "/wallpaper"; Flags: nowait runasoriginaluser; Check: WallpaperWasRunning
; The same thing as right-clicking a .scr and choosing Install: Screen Saver
; Settings opens with ASCII Reef picked. Run as the signed-in user, so the
; choice lands in their profile.
Filename: "{sys}\rundll32.exe"; Parameters: "desk.cpl,InstallScreenSaver {sys}\AsciiReef.scr"; Description: "Open Screen Saver Settings with ASCII Reef selected"; Flags: postinstall nowait skipifsilent runasoriginaluser
Filename: "{app}\AsciiReef.exe"; Parameters: "/wallpaper"; Description: "Start the live wallpaper"; Flags: postinstall nowait skipifsilent runasoriginaluser unchecked; Check: not WallpaperWasRunning

[Code]
const
  WM_CLOSE = $0010;
  SYNCHRONIZE = $00100000;
  PROCESS_QUERY_LIMITED_INFORMATION = $1000;
  GENERIC_WRITE = $40000000;
  FILE_SHARE_ALL = 7;
  OPEN_EXISTING = 3;
  WallpaperClass = 'AsciiReefWallpaper';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  ApprovedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';
  RunValue = 'ASCII Reef';

var
  // a live wallpaper was running when Setup started installing
  WallpaperRan: Boolean;
  // the program file it ran, when Setup could tell
  WallpaperExe: String;
  // the files are in place; [Run] restarts the wallpaper from here on
  Installed: Boolean;

function GetWindowThreadProcessId(Wnd: HWND; var ProcessId: DWORD): DWORD;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function OpenProcess(Access: DWORD; Inherit: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';
function QueryFullProcessImageName(Process: THandle; Flags: DWORD; Name: String; var Size: DWORD): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
// Setup is a 32-bit program, so handles fit an Integer (-1 is invalid)
function CreateFile(Name: String; Access, Share: DWORD; Security: Integer; Disposition, Flags: DWORD;
  Template: Integer): Integer;
  external 'CreateFileW@kernel32.dll stdcall';
function CloseFileHandle(Handle: Integer): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

// The program file a process runs, or '' when it can't be read.
function ProcessExe(Process: THandle): String;
var
  Size: DWORD;
begin
  Size := 1024;
  SetLength(Result, Size);
  if QueryFullProcessImageName(Process, 0, Result, Size) then
    SetLength(Result, Size)
  else
    Result := '';
end;

// Whether no running program holds Path any more: a running .exe can't be
// opened for writing. WOW64 redirection is off so System32 means System32.
function FileFree(Path: String): Boolean;
var
  Handle: Integer;
  Redirection: Boolean;
begin
  Result := True;
  if Path = '' then
    Exit;
  Redirection := EnableFsRedirection(False);
  try
    if FileExists(Path) then
    begin
      Handle := CreateFile(Path, GENERIC_WRITE, FILE_SHARE_ALL, 0, OPEN_EXISTING, 0, 0);
      if Handle = -1 then
        Result := False
      else
        CloseFileHandle(Handle);
    end;
  finally
    EnableFsRedirection(Redirection);
  end;
end;

// The files Setup replaces or removes, and the one the wallpaper ran, are free.
function WallpaperFilesFree(): Boolean;
begin
  Result := FileFree(ExpandConstant('{app}\AsciiReef.exe')) and FileFree(WallpaperExe);
end;

// Closes the live wallpaper running on this desktop, if there is one, and
// waits until its program file is free to be replaced or removed. It takes
// WM_CLOSE on its hidden tray window as a request to quit. Setup can't open
// the process of another account (an elevation with another admin's
// password), so then it watches the window and the files instead. Returns
// whether one was running.
function CloseWallpaper(): Boolean;
var
  Wnd: HWND;
  Pid: DWORD;
  Process: THandle;
  Tries, Waited: Integer;
  Exe: String;
begin
  Result := False;
  Tries := 0;
  Wnd := FindWindowByClassName(WallpaperClass);
  while (Wnd <> 0) and (Tries < 5) do
  begin
    Result := True;
    Pid := 0;
    GetWindowThreadProcessId(Wnd, Pid);
    Process := 0;
    if Pid <> 0 then
      Process := OpenProcess(SYNCHRONIZE or PROCESS_QUERY_LIMITED_INFORMATION, False, Pid);
    if Process <> 0 then
    begin
      Exe := ProcessExe(Process);
      if Exe <> '' then
        WallpaperExe := Exe;
    end;
    PostMessage(Wnd, WM_CLOSE, 0, 0);
    if Process <> 0 then
    begin
      WaitForSingleObject(Process, 5000);
      CloseHandle(Process);
    end
    else
    begin
      Waited := 0;
      while (FindWindowByClassName(WallpaperClass) <> 0) and (Waited < 5000) do
      begin
        Sleep(250);
        Waited := Waited + 250;
      end;
    end;
    Tries := Tries + 1;
    Wnd := FindWindowByClassName(WallpaperClass);
  end;
  if not Result then
    Exit;
  // the window goes a moment before the process lets go of its file
  Waited := 0;
  while not WallpaperFilesFree() and (Waited < 5000) do
  begin
    Sleep(250);
    Waited := Waited + 250;
  end;
  if Wnd <> 0 then
    Log('The live wallpaper is still running after ' + IntToStr(Tries) + ' request(s) to close')
  else if not WallpaperFilesFree() then
    Log('Closed the live wallpaper, but its program file is still in use')
  else
    Log('Closed the live wallpaper (' + IntToStr(Tries) + ' request(s)); it ran ' + WallpaperExe);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  // again after Back on a later page: what was closed the first time still counts
  WallpaperRan := CloseWallpaper() or WallpaperRan;
  Result := '';
end;

function WallpaperWasRunning(): Boolean;
begin
  Result := WallpaperRan;
end;

// The program to start the wallpaper again with: the one it ran, else the
// installed one. '' when neither is there (a cancelled first install).
function WallpaperProgram(Param: String): String;
begin
  Result := WallpaperExe;
  if (Result = '') or not FileExists(Result) then
    Result := ExpandConstant('{app}\AsciiReef.exe');
  if not FileExists(Result) then
    Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    Installed := True;
end;

// Setup closed the wallpaper but stopped before the [Run] section (cancelled,
// or the install failed and rolled back): start it again as it was.
procedure DeinitializeSetup();
var
  Exe: String;
  Code: Integer;
begin
  if WallpaperRan and not Installed then
  begin
    Exe := WallpaperProgram('');
    if Exe <> '' then
      ExecAsOriginalUser(Exe, '/wallpaper', '', SW_SHOWNORMAL, ewNoWait, Code);
  end;
end;

// Uninstalling: where the installed copy is someone's screen saver, turn the
// screen saver setting off instead of leaving it pointing at a missing file.
// Only the copy in System32 counts; an AsciiReef.scr in another folder stays
// someone's choice. Screen Saver Settings saves the 8.3 short path
// (...\ASCIIR~1.SCR), so compare short paths as well. usUninstall comes
// before any file is removed, so the installed file's short name still
// resolves (64-bit install mode turns off WOW64 redirection for GetShortName).
function SamePath(Path, Installed: String): Boolean;
begin
  Result := (CompareText(Path, Installed) = 0) or
    (CompareText(GetShortName(Path), GetShortName(Installed)) = 0);
end;

procedure ClearScreenSaver(RootKey: Integer; Desktop: String);
var
  Current: String;
begin
  if RegQueryStringValue(RootKey, Desktop, 'SCRNSAVE.EXE', Current) then
    if SamePath(Current, ExpandConstant('{sys}\AsciiReef.scr')) then
      RegDeleteValue(RootKey, Desktop, 'SCRNSAVE.EXE');
end;

// The program a Run value starts: the quoted path, or up to the first space.
function CommandProgram(Command: String): String;
var
  P: Integer;
begin
  Command := Trim(Command);
  if (Length(Command) > 0) and (Command[1] = '"') then
  begin
    Delete(Command, 1, 1);
    P := Pos('"', Command);
  end
  else
    P := Pos(' ', Command);
  if P > 0 then
    Result := Copy(Command, 1, P - 1)
  else
    Result := Command;
end;

// "Start with Windows" from the wallpaper's tray menu: drop the entry when it
// starts the installed AsciiReef.exe, along with Task Manager's on/off state
// for it. An entry for a copy somewhere else stays.
procedure ClearStartup(RootKey: Integer; Prefix: String);
var
  Command: String;
begin
  if RegQueryStringValue(RootKey, Prefix + RunKey, RunValue, Command) then
    if SamePath(CommandProgram(Command), ExpandConstant('{app}\AsciiReef.exe')) then
    begin
      RegDeleteValue(RootKey, Prefix + RunKey, RunValue);
      RegDeleteValue(RootKey, Prefix + ApprovedKey, RunValue);
    end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Users: TArrayOfString;
  I: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    CloseWallpaper();
    ClearScreenSaver(HKCU, 'Control Panel\Desktop');
    ClearStartup(HKCU, '');
    // HKCU belongs to whoever approved the elevation, which can be another
    // admin account, so also look in every signed-in user's settings
    if RegGetSubkeyNames(HKU, '', Users) then
      for I := 0 to GetArrayLength(Users) - 1 do
        if Pos('_Classes', Users[I]) = 0 then
        begin
          ClearScreenSaver(HKU, Users[I] + '\Control Panel\Desktop');
          ClearStartup(HKU, Users[I] + '\');
        end;
  end;
end;
