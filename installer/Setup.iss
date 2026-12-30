#if Ver < EncodeVer(7, 1, 0)
  #error Inno Setup 7.1 or later is required.
#endif
#ifndef AppVersion
  #error Run installer\Build.ps1, which supplies the version from Cargo.toml.
#endif

#define AppName "Gozler"
#define AppId "gozler"
#define DefaultShortcut "Win+S"

; The service name, gozler_core::proto::SERVICE_NAME. It stays "gozler" across
; versions, and it is not "goz", the upstream service installed beside it.
#define ServiceName "gozler"
; The install folder and the folder of the service log that
; init_service_tracing in service.rs writes.
#define AppFolder "{autopf}\Gozler"
#define LogFolder "{win}\Logs\Gozler"
; The window's single-instance mutex, window class and exit request, and the
; answer that it exits: INSTANCE_MUTEX, WINDOW_CLASS, EXIT_MESSAGE and
; EXIT_CLOSES in gozler-ui's app module.
#define InstanceMutex "Local\gozler.ui"
#define WindowClass "gozler.ui"
#define ExitMessage "gozler.ui.exit"
#define ExitCloses 1
; The request to close the dialogs, and the answer while they close:
; CLOSE_DIALOGS_MESSAGE and DIALOGS_CLOSE in the same module.
#define CloseDialogsMessage "gozler.ui.close_dialogs"
#define DialogsClose 1

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppCopyright=Copyright (C) 2026 Synapse N.V. and Mustafa Ahci
AppPublisherURL={#AppUrl}
AppUpdatesURL={#AppUrl}/releases/latest
; Installed apps shows this icon; without it, the uninstaller's generic one.
UninstallDisplayIcon={app}\gozler-ui.exe
VersionInfoVersion={#AppVersion}
DefaultDirName={#AppFolder}
UsePreviousAppDir=yes
UsePreviousSetupType=no
AlwaysShowComponentsList=no
; Installing the service and the machine PATH entry needs administrator rights.
PrivilegesRequired=admin
; The x86 setup engine is smaller; the installed binaries stay x64.
SetupArchitecture=x86
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableDirPage=no
DirExistsWarning=no
DisableReadyPage=yes
AllowNetworkDrive=no
DisableProgramGroupPage=yes
DisableWelcomePage=yes
WizardStyle=modern dynamic
WizardSizePercent=120,120
OutputDir=..\target\installer
OutputBaseFilename=gozler-{#AppVersion}-x64-Setup
Compression=lzma2/max
SolidCompression=yes
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WizardSelectDir=Install location
SelectDirLabel3=Install [name] in this folder.
SelectDirBrowseLabel=To use another folder, select Browse.
DiskSpaceMBLabel=Needs [mb] MB of free disk space.
WizardSelectComponents=Choose settings
SelectComponentsDesc=Which settings do you want on?
; Empty, so the type choice comes right under the title. StandardSummary
; takes the place of the checkboxes under Standard.
SelectComponentsLabel2=
UninstallAppRunningError={#AppName} is running. To close it, choose File > Exit in its window, or Exit on the menu of its icon in the notification area.%n%nThen click OK to continue, or Cancel to stop uninstalling.

[CustomMessages]
WhatsNew=What's new
CloseNotes=Close
StandardInstall=Standard install (recommended)
AdvancedInstall=Advanced install
StandardSummary=Standard turns on:%n-  Start at sign-in, and keep running%n-  {#DefaultShortcut} for Search, replacing Windows Search and Win+Shift+S%n-  SSD wear and file system warnings at their default limits%nSelect Advanced to change these.
SavedSettingsUnavailable=Setup couldn't read your settings. Advanced keeps them. Select Standard to apply the defaults.
StartAtSignIn=Start when I sign in
SearchShortcut=Show Search with %1, replacing Windows Search and Win+Shift+S
; Takes the place of SearchShortcut when another shortcut is saved, which
; stays unless the person selects this.
SwitchShortcut=Switch Search to %1, replacing Windows Search and Win+Shift+S
KeepRunning=Keep running after I close the window
DiskWarning=Warn me about SSD wear and file system problems
; The folder page on an update, whose folder can't change.
UpdateFolder=An update stays in the same folder.
SetupSettingsFailed=Your selected settings couldn't be saved.
CommandLineFailed=Command-line setup couldn't be completed.
ResetSettingsFailed=Your saved settings couldn't be removed.
ResetSharedFailed=The shared search settings couldn't be reset.
StartService=Starting the {#AppName} service...
ServiceFailed=The search service couldn't be started.
CleanupCaption=Keep or remove other programs
CleanupDescription={#AppName} works with or without these programs.
CleanupText=For each program you select, Setup deletes its program files. A folder that then holds nothing else is removed, also from PATH.
CleanGoz=Remove goz from %1
CleanOldGozler=Remove the other copy of {#AppName} from %1
CleaningUp=Finishing installation...
GozFailed=Setup couldn't remove goz (error code %1).%n%nTo remove goz's service, open a terminal as administrator and run:%n  pushd "%2"%n  .\gozd.exe uninstall%n%nIf the command succeeds, delete goz.exe and gozd.exe from that folder.
SeeEveryFileItem=Let %1 see every file name, even in folders they can't open
WindowStays={#AppName} is still running, so Setup can't replace it.%n%nExit {#AppName}, then try again.

[Types]
Name: "standard"; Description: "{cm:StandardInstall}"
Name: "advanced"; Description: "{cm:AdvancedInstall}"; Flags: iscustom

[Components]
Name: "signin"; Description: "{cm:StartAtSignIn}"; Types: standard; Flags: disablenouninstallwarning
Name: "running"; Description: "{cm:KeepRunning}"; Types: standard; Flags: disablenouninstallwarning
Name: "shortcut"; Description: "{cm:SearchShortcut,{#DefaultShortcut}}"; Types: standard; Flags: disablenouninstallwarning
Name: "alerts"; Description: "{cm:DiskWarning}"; Types: standard; Flags: disablenouninstallwarning
; Stays last: SpaceSettingsRows draws a line above the last row.
Name: "visibility"; Description: "{code:VisibilityCaption}"; Flags: disablenouninstallwarning; Check: OfferVisibility

[Files]
#ifdef WhatsNewFile
Source: "{#WhatsNewFile}"; Flags: dontcopy noencryption
#endif
Source: "..\target\release\gozler-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\gozlerd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\gozler.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\gozler-ui.exe"

[Run]
; The window runs as the person who started the setup, not as administrator,
; so its settings, its sign-in entry and its File Explorer command are that
; person's.
Filename: "{app}\gozler-ui.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: postinstall nowait skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{app}\gozlerd.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveService"

[UninstallDelete]
Type: filesandordirs; Name: "{#LogFolder}"

[Code]
const
  EnvironmentKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  SMTO_ABORTIFHUNG = 2;
  SMTO_NOTIMEOUTIFNOTHUNG = 8;
  PROCESS_TERMINATE = $0001;
  PROCESS_QUERY_LIMITED_INFORMATION = $1000;
  SYNCHRONIZE = $00100000;
  // The service's settings key and its list of users and groups who see
  // every file: SETTINGS_KEY and SEE_EVERY_FILE_VALUE in gozler-core's
  // include module.
  SettingsKey = 'SOFTWARE\Gozler';
  SeeEveryFileValue = 'SeeEveryFile';
  DefaultShortcut = '{#DefaultShortcut}';
  WTS_CURRENT_SESSION = $FFFFFFFF;
  WTSUserName = 5;
  WTSDomainName = 7;
  LB_SETITEMHEIGHT = $01A0;
  LB_GETITEMHEIGHT = $01A1;
  // Pixels at 100% between the text of two settings, in the checkbox list
  // and in the Standard summary.
  SettingsGap = 8;

type
  // A goz or an earlier gozler that people run: one that a service runs or
  // that a PATH finds. Copies elsewhere, such as backups, are never found.
  TFound = record
    Folder: String;
    IsGoz: Boolean;
    // The program its service runs, or '' when only a PATH finds it.
    Daemon: String;
    // Its checkbox on CleanupPage.
    Item: Integer;
  end;

var
  Found: array of TFound;
  // Created only when something is found.
  CleanupPage: TInputOptionWizardPage;
  SignedInUser: String;
  // The choices that ReadSetupChoices read, which an update keeps unless the
  // person changes them.
  SavedSignIn, SavedRunning, SavedAlerts, SavedShortcut: Boolean;
  Upgrade: Boolean;
  SettingsLoaded: Boolean;
  // Setup stopped the running service and has not started one since.
  ServiceStopped: Boolean;
  // One label for each line, so the lines have the checkbox list's gaps.
  StandardSummary: array of TNewStaticText;
  // The line above the visibility checkbox, which is not one of the settings
  // Standard turns on; nil when it is not offered.
  VisibilityLine: TBevel;
  // Inno's own handler, which shows the checkboxes only for Advanced.
  TypesComboChangeInno: TNotifyEvent;
#ifdef WhatsNewFile
  WhatsNewButton: TNewButton;
#endif

#ifdef WhatsNewFile
procedure ShowWhatsNew(Sender: TObject);
var
  Dialog: TSetupForm;
  Notes: TRichEditViewer;
  CloseButton: TNewButton;
  NotesFile: String;
  Content: AnsiString;
begin
  NotesFile := ExpandConstant('{tmp}\WhatsNew.rtf');
  if not FileExists(NotesFile) then
    ExtractTemporaryFile('WhatsNew.rtf');
  if not LoadStringFromFile(NotesFile, Content) then exit;
  Dialog := CreateCustomForm(720, 500, True, True);
  try
    Dialog.Caption := CustomMessage('WhatsNew');
    Dialog.BorderStyle := bsSizeable;
    Dialog.BorderIcons := [biSystemMenu, biMaximize];
    Dialog.Constraints.MinWidth := ScaleX(360);
    Dialog.Constraints.MinHeight := ScaleY(240);
    Dialog.Position := poMainFormCenter;
    CloseButton := TNewButton.Create(Dialog);
    CloseButton.Parent := Dialog;
    CloseButton.SetBounds(Dialog.ClientWidth - ScaleX(87), Dialog.ClientHeight - ScaleY(35),
      ScaleX(75), ScaleY(23));
    CloseButton.Anchors := [akRight, akBottom];
    CloseButton.Caption := CustomMessage('CloseNotes');
    CloseButton.ModalResult := mrOk;
    CloseButton.Default := True;
    CloseButton.Cancel := True;
    Notes := TRichEditViewer.Create(Dialog);
    Notes.UseRichEdit := True;
    Notes.Parent := Dialog;
    Notes.SetBounds(ScaleX(12), ScaleY(12), Dialog.ClientWidth - ScaleX(24),
      CloseButton.Top - ScaleY(24));
    Notes.Anchors := [akLeft, akTop, akRight, akBottom];
    Notes.ReadOnly := True;
    Notes.Font.Size := 11;
    Notes.ScrollBars := ssVertical;
    Notes.RTFText := Content;
    Dialog.ActiveControl := Notes;
    Dialog.ShowModal;
  finally
    Dialog.Free;
  end;
end;
#endif

function ReadSetupChoices: Boolean;
var
  Code: Integer;
begin
  Result := False;
  // The bundled reader uses the same settings and bits as this Setup, even
  // on an upgrade from a version that counted different warnings.
  try
    ExtractTemporaryFile('gozler-ui.exe');
    // {tmp} admits only the account that elevated, which is not the original
    // user's when an administrator's password elevated Setup. So Users may
    // read and run this copy, and it does not start in {tmp}.
    Exec(ExpandConstant('{sys}\icacls.exe'),
      ExpandConstant('"{tmp}\gozler-ui.exe" /grant *S-1-5-32-545:(RX)'), '', SW_HIDE,
      ewWaitUntilTerminated, Code);
    if not ExecAsOriginalUser(ExpandConstant('{tmp}\gozler-ui.exe'),
      '--read-setup-settings ' + DefaultShortcut, ExpandConstant('{sys}'), SW_HIDE,
      ewWaitUntilTerminated, Code) then
    begin
      Log(Format('Starting the setup settings reader failed: error=%d', [Code]));
      exit;
    end;
  except
    Log(GetExceptionMessage);
    exit;
  end;
  if (Code < 256) or (Code > 511) then
  begin
    Log(Format('Reading setup choices failed: code=%d', [Code]));
    exit;
  end;
  SavedSignIn := (Code and 1) <> 0;
  SavedRunning := (Code and 2) <> 0;
  SavedAlerts := (Code and 4) <> 0;
  SavedShortcut := (Code and 8) <> 0;
  WizardSelectComponents('!alerts,!signin,!running,!shortcut');
  if SavedAlerts then WizardSelectComponents('alerts');
  if SavedSignIn then WizardSelectComponents('signin');
  if SavedRunning then WizardSelectComponents('running');
  if SavedShortcut then WizardSelectComponents('shortcut');
  // Another shortcut is saved.
  if (Code and 16) <> 0 then
  begin
    // The list holds the components in their [Components] order, so item 2
    // is shortcut; only visibility, which comes last, can be left out.
    WizardForm.ComponentsList.ItemCaption[2] :=
      FmtMessage(CustomMessage('SwitchShortcut'), [DefaultShortcut]);
  end;
  Result := True;
end;

function SetupValue(const Component: String; const Saved, Standard: Boolean): String;
var
  Selected: Boolean;
begin
  Selected := WizardIsComponentSelected(Component);
  if Upgrade and not Standard and (Selected = Saved) then
    Result := 'keep'
  else
    Result := IntToStr(Ord(Selected));
end;

function SaveSetupChoices: Boolean;
var
  Code: Integer;
  Shortcut, Alerts, Parameters: String;
  Standard: Boolean;
begin
  Result := True;
  Standard := WizardSetupType(False) = 'standard';
  if WizardSilent or (Upgrade and not SettingsLoaded and not Standard) then exit;
  Shortcut := SetupValue('shortcut', SavedShortcut, Standard);
  if Shortcut = '1' then
    Shortcut := DefaultShortcut
  else if Shortcut = '0' then
    Shortcut := '-';
  if Standard then
    Alerts := 'default'
  else
    Alerts := SetupValue('alerts', SavedAlerts, Standard);
  // Inno reads a line that starts with a bracket as a section.
  Parameters := Format('--setup-settings %s %s %s %s', [
    SetupValue('signin', SavedSignIn, Standard), SetupValue('running', SavedRunning, Standard),
    Alerts, Shortcut]);
  try
    Result := ExecAsOriginalUser(ExpandConstant('{app}\gozler-ui.exe'), Parameters, '', SW_HIDE,
      ewWaitUntilTerminated, Code) and (Code = 0);
  except
    Log(GetExceptionMessage);
    Result := False;
  end;
  if not Result then
    Log(Format('Saving setup choices failed: code=%d', [Code]));
end;

function NormalFolder(Folder: String): String;
begin
  Folder := Trim(Folder);
  StringChangeEx(Folder, '"', '', True);
  Result := RemoveBackslashUnlessRoot(Folder);
end;

function SameFolder(const A, B: String): Boolean;
begin
  Result := CompareText(NormalFolder(A), NormalFolder(B)) = 0;
end;

// Puts the install folder on the machine PATH just before the first folder
// there that holds another gozler.exe, or at the end when none does, so the
// gozler this setup installs is the one a terminal runs even when an older
// copy is kept. The machine PATH comes before the user PATH, so a copy on
// the user PATH never wins.
function AddAppToPath: Boolean;
var
  Original, Path, Kept, Entry, App: String;
  Semicolon: Integer;
  Placed: Boolean;
begin
  Result := False;
  App := ExpandConstant('{app}');
  if not RegQueryStringValue(HKLM, EnvironmentKey, 'Path', Original) then
    if RegValueExists(HKLM, EnvironmentKey, 'Path') then exit;
  Path := Original + ';';
  Kept := '';
  Placed := False;
  while Path <> '' do
  begin
    Semicolon := Pos(';', Path);
    Entry := Copy(Path, 1, Semicolon - 1);
    Delete(Path, 1, Semicolon);
    if (Entry = '') or SameFolder(Entry, App) then
      continue;
    if not Placed and (Pos('%', Entry) = 0) and
      FileExists(NormalFolder(Entry) + '\gozler.exe') then
    begin
      Kept := Kept + App + ';';
      Placed := True;
    end;
    Kept := Kept + Entry + ';';
  end;
  if not Placed then
    Kept := Kept + App + ';';
  Kept := Copy(Kept, 1, Length(Kept) - 1);
  Result := (Kept = Original) or
    RegWriteExpandStringValue(HKLM, EnvironmentKey, 'Path', Kept);
end;

// Removes every entry that names Folder from the PATH in RootKey: the machine
// PATH under HKLM or the user PATH under HKCU. An entry may quote the folder
// or end with a backslash; every other entry stays as written.
procedure RemoveFolderFromPath(const RootKey: Integer; const SubKey, Folder: String);
var
  Path, Kept, Entry: String;
  Semicolon: Integer;
  Changed: Boolean;
begin
  if not RegQueryStringValue(RootKey, SubKey, 'Path', Path) then exit;
  Kept := '';
  Changed := False;
  Path := Path + ';';
  while Path <> '' do
  begin
    Semicolon := Pos(';', Path);
    Entry := Copy(Path, 1, Semicolon - 1);
    Delete(Path, 1, Semicolon);
    if (Entry <> '') and SameFolder(Entry, Folder) then
      Changed := True
    else
      Kept := Kept + Entry + ';';
  end;
  if Changed then
    RegWriteExpandStringValue(RootKey, SubKey, 'Path', Copy(Kept, 1, Length(Kept) - 1));
end;

// The program the service Name runs, from an ImagePath such as
// "C:\Program Files\goz\gozd.exe" run --service, or '' when there is none.
function ServiceProgram(const Name: String): String;
var
  ImagePath: String;
  Quote: Integer;
begin
  Result := '';
  if not RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Services\' + Name,
    'ImagePath', ImagePath) then exit;
  if Copy(ImagePath, 1, 1) = '"' then
  begin
    Delete(ImagePath, 1, 1);
    Quote := Pos('"', ImagePath);
    if Quote > 0 then
      Result := Copy(ImagePath, 1, Quote - 1);
  end
  else if Pos(' ', ImagePath) > 0 then
    Result := Copy(ImagePath, 1, Pos(' ', ImagePath) - 1)
  else
    Result := ImagePath;
  if not FileExists(Result) then
    Result := '';
end;

// Records a goz or an earlier gozler in Folder, unless it is this install, a
// Cargo build output such as target\release, which holds programs someone
// compiled rather than installed, or a folder already recorded. Daemon is
// the program its service runs, or ''.
procedure AddFound(const Folder: String; const IsGoz: Boolean; const Daemon: String);
var
  I: Integer;
begin
  if (Folder = '') or SameFolder(Folder, WizardDirValue) or
    DirExists(Folder + '\.fingerprint') then exit;
  for I := 0 to GetArrayLength(Found) - 1 do
    if SameFolder(Found[I].Folder, Folder) then exit;
  I := GetArrayLength(Found);
  SetArrayLength(Found, I + 1);
  Found[I].Folder := NormalFolder(Folder);
  Found[I].IsGoz := IsGoz;
  Found[I].Daemon := Daemon;
  Found[I].Item := -1;
end;

// Records the goz or gozler that a folder on the PATH in RootKey holds. Only
// the folder itself is looked at, never its subfolders. An entry built from
// an environment variable names a system folder, not a hand install.
procedure FindOnPath(const RootKey: Integer; const SubKey: String);
var
  Path, Entry: String;
  Semicolon: Integer;
begin
  if not RegQueryStringValue(RootKey, SubKey, 'Path', Path) then exit;
  Path := Path + ';';
  while Path <> '' do
  begin
    Semicolon := Pos(';', Path);
    Entry := NormalFolder(Copy(Path, 1, Semicolon - 1));
    Delete(Path, 1, Semicolon);
    if (Entry <> '') and (Pos('%', Entry) = 0) then
    begin
      if FileExists(Entry + '\gozler.exe') then
        AddFound(Entry, False, '')
      else if FileExists(Entry + '\goz.exe') then
        AddFound(Entry, True, '');
    end;
  end;
end;

// Buffer receives the address of the text. Pascal Script has no pointer
// type, so it is a pointer-sized integer, which only lstrlenW, lstrcpynW and
// WTSFreeMemory read.
function WTSQuerySessionInformation(Server: THandle; SessionId: DWORD; InfoClass: Integer;
  var Buffer: NativeInt; var Bytes: DWORD): BOOL;
  external 'WTSQuerySessionInformationW@wtsapi32.dll stdcall';
procedure WTSFreeMemory(Memory: NativeInt);
  external 'WTSFreeMemory@wtsapi32.dll stdcall';
function lstrlenW(Text: NativeInt): Integer;
  external 'lstrlenW@kernel32.dll stdcall';
function lstrcpynW(Target: String; Source: NativeInt; MaxLength: Integer): NativeInt;
  external 'lstrcpynW@kernel32.dll stdcall';

// The InfoClass text of the Windows session that runs the setup, or '' when
// Windows gives none.
function SessionText(const InfoClass: Integer): String;
var
  Buffer: NativeInt;
  Bytes: DWORD;
  Count: Integer;
begin
  Result := '';
  if not WTSQuerySessionInformation(0, WTS_CURRENT_SESSION, InfoClass, Buffer, Bytes) then
    exit;
  Count := lstrlenW(Buffer);
  if Count > 0 then
  begin
    SetLength(Result, Count);
    lstrcpynW(Result, Buffer, Count + 1);
  end;
  WTSFreeMemory(Buffer);
end;

// The user signed in to the session that runs the setup, as DOMAIN\name, or
// '' when nobody is, as in session 0. It is the session's user, not the
// account that approved the elevation, so an install that another
// administrator approved names the person who started it.
function SessionUser: String;
var
  Name, Domain: String;
begin
  Result := '';
  Name := SessionText(WTSUserName);
  if Name = '' then exit;
  Domain := SessionText(WTSDomainName);
  if Domain = '' then
    Result := Name
  else
    Result := Domain + '\' + Name;
end;

function InitializeSetup: Boolean;
begin
  Upgrade := RegKeyExists(HKLM64, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#AppId}_is1');
  SignedInUser := SessionUser;
  Result := True;
end;

function OfferVisibility: Boolean;
begin
  Result := not WizardSilent and not Upgrade and (SignedInUser <> '');
end;

function VisibilityCaption(Param: String): String;
begin
  Result := FmtMessage(CustomMessage('SeeEveryFileItem'), [SignedInUser]);
end;

// The page that offers to remove each goz and earlier gozler in Found.
procedure CreateCleanupPage(After: Integer);
var
  I: Integer;
begin
  CleanupPage := CreateInputOptionPage(After, CustomMessage('CleanupCaption'),
    CustomMessage('CleanupDescription'), CustomMessage('CleanupText'), False, False);
  for I := 0 to GetArrayLength(Found) - 1 do
    if Found[I].IsGoz then
    begin
      Found[I].Item := CleanupPage.Add(
        FmtMessage(CustomMessage('CleanGoz'), [Found[I].Folder]));
      // Every setup starts with goz kept, because gozler runs beside it and
      // removing goz is a choice, never a step gozler needs.
      CleanupPage.Values[Found[I].Item] := False;
    end
    else
    begin
      Found[I].Item := CleanupPage.Add(
        FmtMessage(CustomMessage('CleanOldGozler'), [Found[I].Folder]));
      CleanupPage.Values[Found[I].Item] := True;
    end;
end;

function SetTimer(Window: HWND; Id: NativeUInt; Interval: Cardinal; Callback: NativeInt): NativeUInt;
  external 'SetTimer@user32.dll stdcall';
function KillTimer(Window: HWND; Id: NativeUInt): BOOL;
  external 'KillTimer@user32.dll stdcall';
function SetForegroundWindow(Window: HWND): BOOL;
  external 'SetForegroundWindow@user32.dll stdcall';

procedure mouse_event(Flags, X, Y, Data: DWORD; ExtraInfo: NativeUInt);
  external 'mouse_event@user32.dll stdcall';

// Windows lets only the program that had the last input take the front, and
// that is never Setup, because the person answered the administrator prompt or
// used another window. The empty mouse event moves and clicks nothing, and it
// makes Setup that program. Without it the taskbar button only flashes.
procedure BringWizardToFront;
begin
  mouse_event(0, 0, 0, 0, 0);
  BringToFrontAndRestore;
  SetForegroundWindow(WizardForm.Handle);
end;

procedure WizardShown(Window: HWND; Message: Cardinal; Id: NativeUInt; Time: DWORD);
begin
  if not WizardForm.Visible then exit;
  KillTimer(0, Id);
  BringWizardToFront;
end;

// The height for row I, from the height that Inno measured for it.
function SettingsRowHeight(const I: Integer): Integer;
begin
  Result := SendMessage(WizardForm.ComponentsList.Handle, LB_GETITEMHEIGHT, I, 0) - 4 +
    ScaleY(SettingsGap);
end;

// Inno makes each row its text's height plus 4 pixels, which leaves the text
// of two rows almost touching. Each row gets its text's height plus
// SettingsGap instead. Inno draws the text in the middle of its row, so the
// gap between any two rows' text is SettingsGap, also when a row wraps. The
// visibility checkbox, the last component when it is offered, has a line on
// the edge between its row and the row above, where a selected row's
// highlight ends. The list ends after its last row and never scrolls, so a
// row's top is the sum of the heights above it.
// Inno rounds a row up to an even height, so a gap can be 1 pixel larger.
// Changing Offset first makes Inno measure the rows again, so the rows never
// grow twice. The list gets its height before its rows do, because a new
// size can make Inno measure them again.
procedure SpaceSettingsRows;
var
  List: TNewCheckListBox;
  I, Height, Top: Integer;
begin
  List := WizardForm.ComponentsList;
  List.Offset := List.Offset + 1;
  List.Offset := List.Offset - 1;
  Top := 0;
  for I := 0 to List.Items.Count - 1 do
    Top := Top + SettingsRowHeight(I);
  List.Height := Top + List.Height - List.ClientHeight;
  Top := 0;
  for I := 0 to List.Items.Count - 1 do
  begin
    if (VisibilityLine <> nil) and (I = List.Items.Count - 1) then
      VisibilityLine.SetBounds(0, Top - 1, List.ClientWidth, 2);
    Height := SettingsRowHeight(I);
    SendMessage(List.Handle, LB_SETITEMHEIGHT, I, Height);
    Top := Top + Height;
  end;
  List.Invalidate;
end;

// Lays out the summary's lines from Top down, SettingsGap apart.
procedure CreateStandardSummary(Top: Integer);
var
  Lines: TStringList;
  I: Integer;
begin
  Lines := TStringList.Create;
  try
    Lines.Text := CustomMessage('StandardSummary');
    SetArrayLength(StandardSummary, Lines.Count);
    for I := 0 to Lines.Count - 1 do
    begin
      StandardSummary[I] := TNewStaticText.Create(WizardForm);
      StandardSummary[I].Parent := WizardForm.ComponentsList.Parent;
      StandardSummary[I].SetBounds(WizardForm.ComponentsList.Left, Top,
        WizardForm.ComponentsList.Width, 0);
      StandardSummary[I].Anchors := [akLeft, akTop, akRight];
      StandardSummary[I].WordWrap := True;
      StandardSummary[I].Caption := Lines[I];
      Top := Top + StandardSummary[I].Height + ScaleY(SettingsGap);
    end;
  finally
    Lines.Free;
  end;
end;

procedure UpdateSettingsPage;
var
  I: Integer;
  Standard, Unavailable: Boolean;
begin
  Standard := WizardSetupType(False) = 'standard';
  Unavailable := Upgrade and not SettingsLoaded;
  WizardForm.ComponentsList.Visible := not Standard and not Unavailable;
  for I := 0 to GetArrayLength(StandardSummary) - 1 do
    StandardSummary[I].Visible := Standard;
  WizardForm.SelectComponentsLabel.Visible := Unavailable and not Standard;
  // The folder page already shows the required disk space.
  WizardForm.ComponentsDiskSpaceLabel.Visible := False;
  SpaceSettingsRows;
end;

// A list that changes size makes Inno measure its rows again, which undoes
// SpaceSettingsRows. The window's Resize comes after its controls resized.
procedure WizardResized(Sender: TObject);
begin
  SpaceSettingsRows;
end;

procedure TypesChanged(Sender: TObject);
begin
  TypesComboChangeInno(Sender);
  UpdateSettingsPage;
end;

procedure InitializeWizard;
var
  Daemon: String;
  ListTop: Integer;
begin
  // The settings page has no text above the type choice, so the type choice
  // starts at the top of the page, as the folder page's first line does.
  // Below it, the checkbox list or the Standard summary starts as far down as
  // the folder box does below its line on the folder page. SpaceSettingsRows
  // sets the list's height, so the list doesn't grow with the window.
  WizardForm.SelectComponentsLabel.Visible := False;
  WizardForm.TypesCombo.Top := WizardForm.SelectComponentsLabel.Top;
  ListTop := WizardForm.TypesCombo.Top + WizardForm.TypesCombo.Height + WizardForm.DirEdit.Top -
    WizardForm.SelectDirBrowseLabel.Top - WizardForm.SelectDirBrowseLabel.Height;
  WizardForm.ComponentsList.Anchors := [akLeft, akTop, akRight];
  WizardForm.ComponentsList.Top := ListTop;
  // Inno gives a row whose text is shorter than this a fixed height, which
  // SettingsRowHeight would take for the height of its text.
  WizardForm.ComponentsList.MinItemHeight := 0;
  CreateStandardSummary(ListTop);
  if OfferVisibility then
  begin
    VisibilityLine := TBevel.Create(WizardForm);
    VisibilityLine.Parent := WizardForm.ComponentsList;
    VisibilityLine.Shape := bsTopLine;
  end;
  TypesComboChangeInno := WizardForm.TypesCombo.OnChange;
  WizardForm.TypesCombo.OnChange := @TypesChanged;
  WizardForm.OnResize := @WizardResized;
  // Inno sets Back against Next, as old Windows wizards did. Back gets the
  // gap that Next and Cancel have, so the buttons are spaced alike.
  WizardForm.BackButton.Left := WizardForm.NextButton.Left - WizardForm.BackButton.Width -
    (WizardForm.CancelButton.Left - WizardForm.NextButton.Left - WizardForm.NextButton.Width);
  WizardForm.DirBrowseButton.Enabled := not Upgrade;
  WizardForm.DirEdit.ReadOnly := Upgrade;
  // One line, as the text it replaces, because Inno sizes the label only once.
  if Upgrade then
    WizardForm.SelectDirBrowseLabel.Caption := CustomMessage('UpdateFolder');
#ifdef WhatsNewFile
  if not WizardSilent and Upgrade then
  begin
    WhatsNewButton := TNewButton.Create(WizardForm);
    WhatsNewButton.Parent := WizardForm;
    WhatsNewButton.SetBounds(ScaleX(12), WizardForm.NextButton.Top,
      ScaleX(92), WizardForm.NextButton.Height);
    WhatsNewButton.Anchors := [akLeft, akBottom];
    WhatsNewButton.Caption := CustomMessage('WhatsNew');
    WhatsNewButton.OnClick := @ShowWhatsNew;
    WhatsNewButton.Visible := False;
  end;
#endif
  // Services first, so a folder that both a service and a PATH name keeps its
  // service.
  Daemon := ServiceProgram('goz');
  if Daemon <> '' then
    AddFound(ExtractFileDir(Daemon), True, Daemon);
  Daemon := ServiceProgram('{#ServiceName}');
  if Daemon <> '' then
    AddFound(ExtractFileDir(Daemon), False, Daemon);
  FindOnPath(HKLM, EnvironmentKey);
  FindOnPath(HKCU, 'Environment');
  if GetArrayLength(Found) > 0 then
    CreateCleanupPage(wpWelcome);
  if not WizardSilent and Upgrade then
  begin
    SettingsLoaded := ReadSetupChoices;
    WizardForm.TypesCombo.ItemIndex := 1;
    TypesComboChangeInno(WizardForm.TypesCombo);
    if not SettingsLoaded then
    begin
      WizardForm.SelectComponentsLabel.AutoSize := False;
      WizardForm.SelectComponentsLabel.WordWrap := True;
      WizardForm.SelectComponentsLabel.SetBounds(WizardForm.ComponentsList.Left, ListTop,
        WizardForm.ComponentsList.Width, ScaleY(48));
      WizardForm.SelectComponentsLabel.Caption := CustomMessage('SavedSettingsUnavailable');
    end;
  end;
  // Inno shows the wizard only after InitializeWizard and the first
  // CurPageChanged, so the window comes to the front from a timer.
  if not WizardSilent then
    SetTimer(0, 0, 100, CreateCallback(@WizardShown));
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectComponents then
    UpdateSettingsPage;
#ifdef WhatsNewFile
  if WhatsNewButton <> nil then
    WhatsNewButton.Visible := (CurPageID = wpSelectDir) or
      (CurPageID = wpSelectComponents) or (CurPageID = wpFinished);
#endif
end;

// Whether the person chose to remove Found[I]. A silent install removes
// nothing, so a script never removes a program by accident.
function CleanUp(const I: Integer): Boolean;
begin
  Result := False;
  if WizardSilent or SameFolder(Found[I].Folder, WizardDirValue) then exit;
  Result := CleanupPage.Values[Found[I].Item];
end;

// Whether Folder holds nothing but the documents of a hand install's zip.
function HoldsOnlyDocuments(const Folder: String): Boolean;
var
  FindRec: TFindRec;
  Name: String;
begin
  Result := FindFirst(Folder + '\*', FindRec);
  if not Result then exit;
  try
    repeat
      Name := Lowercase(FindRec.Name);
      if (Name <> '.') and (Name <> '..') and (Name <> 'license') and
        (Name <> 'license-mit') and (Name <> 'readme.md') then
        Result := False;
    until not FindNext(FindRec);
  finally
    FindClose(FindRec);
  end;
end;

// Removes the hand install in Found[I]: the programs its zip holds, then the
// folder with the zip's documents. A folder that holds anything else is
// shared with other programs, whose documents these can be and who can need
// the PATH, so it stays as it is. A hand install may use either PATH.
procedure RemoveHandInstall(const I: Integer);
var
  Folder: String;
begin
  Folder := Found[I].Folder;
  if Found[I].IsGoz then
  begin
    DeleteFile(Folder + '\goz.exe');
    DeleteFile(Folder + '\gozd.exe');
  end
  else
  begin
    DeleteFile(Folder + '\gozler.exe');
    DeleteFile(Folder + '\gozlerd.exe');
    DeleteFile(Folder + '\gozler-ui.exe');
  end;
  if not HoldsOnlyDocuments(Folder) then exit;
  DeleteFile(Folder + '\LICENSE');
  DeleteFile(Folder + '\LICENSE-MIT');
  DeleteFile(Folder + '\README.md');
  RemoveDir(Folder);
  RemoveFolderFromPath(HKLM, EnvironmentKey, Folder);
  RemoveFolderFromPath(HKCU, 'Environment', Folder);
end;

// Removes the goz in Found[I]. When its service runs from there, goz's own
// uninstall stops the service and waits for it first, and its logs go too.
procedure RemoveGoz(const I: Integer);
var
  Code: Integer;
begin
  if Found[I].Daemon <> '' then
  begin
    if not Exec(Found[I].Daemon, 'uninstall', '', SW_HIDE, ewWaitUntilTerminated, Code)
      or (Code <> 0) then
    begin
      SuppressibleMsgBox(FmtMessage(CustomMessage('GozFailed'), [IntToStr(Code),
        Found[I].Folder]), mbError, MB_OK, IDOK);
      exit;
    end;
    DelTree(ExpandConstant('{commonappdata}\goz'), True, True, True);
  end;
  RemoveHandInstall(I);
end;

// Gives an existing Folder the case of its name in Folder, such as Gozler for
// the gozler folder an earlier setup made. Windows keeps a folder's name when
// files are written into it, so only a rename changes it. A folder in use
// keeps its old name, which works the same.
procedure MatchFolderCase(const Folder: String);
var
  FindRec: TFindRec;
  Actual: String;
begin
  if not FindFirst(Folder, FindRec) then exit;
  Actual := FindRec.Name;
  FindClose(FindRec);
  if (Actual <> ExtractFileName(Folder)) and
    not RenameFile(ExtractFilePath(Folder) + Actual, Folder) then
    Log(Format('Could not rename %s%s to %s', [ExtractFilePath(Folder), Actual, Folder]));
end;

function RegisterWindowMessage(Name: String): Cardinal;
  external 'RegisterWindowMessageW@user32.dll stdcall';
function SendMessageTimeout(Window: HWND; Msg: Cardinal; WParam, LParam: Longint;
  Flags, Timeout: Cardinal; var Answer: Longint): Longint;
  external 'SendMessageTimeoutW@user32.dll stdcall';
function GetWindowThreadProcessId(Window: HWND; var ProcessId: Cardinal): Cardinal;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function AllowSetForegroundWindow(ProcessId: Cardinal): BOOL;
  external 'AllowSetForegroundWindow@user32.dll stdcall';

// The answer of Window to the registered message Name, and 0 when it gives
// none. No timeout while the window answers other messages, so the person can
// take their time over a question it asks first.
function AskWindow(const Window: HWND; const Name: String): Longint;
var
  Answer: Longint;
begin
  Result := 0;
  if SendMessageTimeout(Window, RegisterWindowMessage(Name), 0, 0,
    SMTO_ABORTIFHUNG or SMTO_NOTIMEOUTIFNOTHUNG, 5000, Answer) <> 0 then
    Result := Answer;
end;

// Asks Window to close its dialogs, because it does not exit while one is
// open, and then to exit as File > Exit does, the request a start of another
// build sends (DESIGN.md: Window lifetime): it exits at once, or asks the
// person first while file operations run. Returns the window's answer to the
// request to exit.
function AskToExit(const Window: HWND): Longint;
var
  ProcessId: Cardinal;
  Waited: Integer;
begin
  Waited := 0;
  while (Waited < 10000) and
    (AskWindow(Window, '{#CloseDialogsMessage}') = {#DialogsClose}) do
  begin
    Sleep(100);
    Waited := Waited + 100;
  end;
  // Lets the window and its Exit question come in front of the setup.
  GetWindowThreadProcessId(Window, ProcessId);
  AllowSetForegroundWindow(ProcessId);
  Result := AskWindow(Window, '{#ExitMessage}');
end;

function CloseOtherWindows: Boolean; forward;

// A running window locks gozler-ui.exe and does not exit when the Restart
// Manager asks it to, so this asks it to exit. True when no window runs any
// more.
function CloseWindow: Boolean;
var
  Window: HWND;
  Waited: Integer;
begin
  Window := FindWindowByClassName('{#WindowClass}');
  if Window <> 0 then
    if AskToExit(Window) = {#ExitCloses} then
    begin
      // The process holds the mutex until it has joined its threads, which
      // can take longer than its window.
      Waited := 0;
      while CheckForMutexes('{#InstanceMutex}') and (Waited < 10000) do
      begin
        Sleep(100);
        Waited := Waited + 100;
      end;
    end;
  Result := not CheckForMutexes('{#InstanceMutex}');
  if Result then
    Result := CloseOtherWindows;
end;

function OpenProcess(Access: DWORD; Inherit: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function QueryFullProcessImageName(Process: THandle; Flags: DWORD; Name: String;
  var Length: DWORD): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function TerminateProcess(Process: THandle; ExitCode: UINT): BOOL;
  external 'TerminateProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

// The open process ProcessId when Executable is what it runs, and 0 otherwise.
// The id comes from a list, and another program can have it by now, so the open
// process itself names its file.
function OpenProgram(const ProcessId: DWORD; const Executable: String): THandle;
var
  Name: String;
  Count: DWORD;
begin
  Result := OpenProcess(PROCESS_TERMINATE or PROCESS_QUERY_LIMITED_INFORMATION or SYNCHRONIZE,
    False, ProcessId);
  if Result = 0 then exit;
  Count := 32767;
  SetLength(Name, Count);
  if QueryFullProcessImageName(Result, 0, Name, Count) then
    if SameText(Copy(Name, 1, Count), Executable) then exit;
  CloseHandle(Result);
  Result := 0;
end;

// Ends each process that runs the program Name of this install and meets
// Condition, the end of a WMI query, and waits until it is gone. A failure
// leaves the files in use to Inno's own message.
procedure EndProcesses(const Name, Condition: String);
var
  Locator, Services, Processes, Listed: Variant;
  Executable: String;
  Process: THandle;
  ProcessId: DWORD;
  I: Integer;
begin
  Executable := ExpandConstant('{app}\') + Name;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Services := Locator.ConnectServer('.', 'root\CIMV2');
    // Not by ExecutablePath, which is empty for a process that never started.
    Processes := Services.ExecQuery(
      'SELECT ProcessId FROM Win32_Process WHERE Name = ''' + Name + '''' + Condition);
    for I := 0 to Processes.Count - 1 do
    begin
      Listed := Processes.ItemIndex(I);
      ProcessId := Listed.ProcessId;
      Process := OpenProgram(ProcessId, Executable);
      if Process <> 0 then
      begin
        if TerminateProcess(Process, 1) then
        begin
          WaitForSingleObject(Process, 5000);
          Log('Ended ' + Executable + ', process ' + IntToStr(ProcessId));
        end;
        CloseHandle(Process);
      end;
    end;
  except
    Log('Listing each running ' + Name + ' failed: ' + GetExceptionMessage);
  end;
end;

// Ends each gozler.exe of this install that still runs. It locks its file, and
// one that hangs, or that was never let to start, does not close when the
// Restart Manager asks. It only reads, so ending it loses a search and no data.
procedure EndSearches;
begin
  EndProcesses('gozler.exe', '');
end;

function GetCurrentProcessId: DWORD;
  external 'GetCurrentProcessId@kernel32.dll stdcall';
function ProcessIdToSessionId(ProcessId: DWORD; var SessionId: DWORD): BOOL;
  external 'ProcessIdToSessionId@kernel32.dll stdcall';

function FindWindowEx(Parent, After: HWND; ClassName, Title: NativeInt): HWND;
  external 'FindWindowExW@user32.dll stdcall';
function GetClassName(Window: HWND; Name: String; MaxCount: Integer): Integer;
  external 'GetClassNameW@user32.dll stdcall';

// A window that CloseWindow does not find locks gozler-ui.exe too: one started
// with --data-dir has its own class and mutex, and another window has no
// mutex. This asks each window of this install on this desktop to exit, as
// CloseWindow does. Then it ends each process that is left in this Windows
// session: its window is on another desktop, as a test's window can be, or does
// not answer, so no message reaches it and the person cannot exit it. The
// window of another signed-in user stays, because it can be in the middle of a
// move, and only that user can answer its Exit question. True when no window
// stays in this session.
function CloseOtherWindows: Boolean;
var
  Executable, Name: String;
  Listed: array of HWND;
  Window: HWND;
  Process: THandle;
  ProcessId: Cardinal;
  Session: DWORD;
  Answer: Longint;
  I, Count: Integer;
begin
  Result := True;
  Executable := ExpandConstant('{app}\gozler-ui.exe');
  // Listed before the first question, because the list cannot go on from a
  // window that has closed.
  Window := FindWindowEx(0, 0, 0, 0);
  while Window <> 0 do
  begin
    SetLength(Name, 256);
    Count := GetClassName(Window, Name, 256);
    // A main window's class is this one, alone or before the suffix that
    // --data-dir adds.
    if Pos('{#WindowClass}', Copy(Name, 1, Count)) = 1 then
    begin
      SetArrayLength(Listed, GetArrayLength(Listed) + 1);
      Listed[GetArrayLength(Listed) - 1] := Window;
    end;
    Window := FindWindowEx(0, Window, 0, 0);
  end;
  for I := 0 to GetArrayLength(Listed) - 1 do
    // 0 for a window that closed with its process's main window.
    if GetWindowThreadProcessId(Listed[I], ProcessId) <> 0 then
    begin
      Process := OpenProgram(ProcessId, Executable);
      if Process <> 0 then
      begin
        Answer := AskToExit(Listed[I]);
        if Answer = {#ExitCloses} then
        begin
          // Not 0 while the process still runs.
          if WaitForSingleObject(Process, 10000) <> 0 then
            Result := False;
        end
        // A window without an Exit of its own, such as a compare window,
        // answers 0, and so does one that does not respond.
        else if Answer <> 0 then
          Result := False;
        CloseHandle(Process);
      end;
    end;
  if Result then
    if ProcessIdToSessionId(GetCurrentProcessId, Session) then
      EndProcesses('gozler-ui.exe', ' AND SessionId = ' + IntToStr(Session));
end;

function RemoveUserSettings: String;
var
  Code: Integer;
begin
  Result := '';
  if not Exec(ExpandConstant('{app}\gozler-ui.exe'), '--remove-settings', '', SW_HIDE,
    ewWaitUntilTerminated, Code) or
    (Code <> 0) then
  begin
    Log(Format('Removing user settings failed: code=%d', [Code]));
    Result := CustomMessage('ResetSettingsFailed');
    if Code <> 1 then Result := Result + #13#10#13#10 + SysErrorMessage(Code);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  // Gozler closes when the person selects Install, not when Setup starts. A
  // failure here keeps Back, so the person can exit Gozler and try again.
  if not CloseWindow then
  begin
    Result := CustomMessage('WindowStays');
    exit;
  end;
  // When Gozler's window closes, Windows puts the next one in front, which can
  // be another program's, and Setup and its messages would stay behind it.
  if not WizardSilent then
    BringWizardToFront;
  EndSearches;
  // The running daemon locks gozlerd.exe, and "gozlerd install" does not
  // restart a service that already runs, so stop it before the files change.
  // net.exe waits for the stop; its error when nothing runs is expected.
  // After Back and Install the service is already stopped, and the error then
  // must not clear what the first stop recorded.
  if Exec(ExpandConstant('{sys}\net.exe'), 'stop {#ServiceName}', '', SW_HIDE,
    ewWaitUntilTerminated, Code) and (Code = 0) then
    ServiceStopped := True;
  Log(Format('net stop {#ServiceName}: code=%d', [Code]));
  // The stopped service no longer holds its log open.
  MatchFolderCase(ExpandConstant('{app}'));
  MatchFolderCase(ExpandConstant('{#LogFolder}'));
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Parameters, Error: String;
  Code, I: Integer;
begin
  if CurStep <> ssPostInstall then exit;
  if not Upgrade and not WizardSilent then
  begin
    Error := RemoveUserSettings;
    if Error <> '' then
      SuppressibleMsgBox(Error, mbError, MB_OK, IDOK);
    if RegKeyExists(HKLM64, SettingsKey) then
      if not RegDeleteKeyIncludingSubkeys(HKLM64, SettingsKey) then
        SuppressibleMsgBox(CustomMessage('ResetSharedFailed'), mbError, MB_OK, IDOK);
  end;
  if not AddAppToPath then
    SuppressibleMsgBox(CustomMessage('CommandLineFailed'), mbError, MB_OK, IDOK);
  WizardForm.StatusLabel.Caption := CustomMessage('StartService');
  // "install" registers the service, or points an existing one at this
  // gozlerd.exe, and starts it. With --see-every-file it first stores the
  // visibility choice, so the first search follows it.
  Parameters := 'install';
  if OfferVisibility and not RegValueExists(HKLM64, SettingsKey, SeeEveryFileValue) then
    if WizardIsComponentSelected('visibility') then
      Parameters := Parameters + ' --see-every-file "' + SignedInUser + '"'
    else
      Parameters := Parameters + ' --see-every-file none';
  ServiceStopped := False;
  if not Exec(ExpandConstant('{app}\gozlerd.exe'), Parameters, '', SW_HIDE,
    ewWaitUntilTerminated, Code) or (Code <> 0) then
  begin
    Log(Format('Installing service failed: code=%d', [Code]));
    SuppressibleMsgBox(CustomMessage('ServiceFailed'), mbError, MB_OK, IDOK);
    exit;
  end;
  if not SaveSetupChoices then
    SuppressibleMsgBox(CustomMessage('SetupSettingsFailed'), mbError, MB_OK, IDOK);
  WizardForm.StatusLabel.Caption := CustomMessage('CleaningUp');
  // The gozler service now runs this setup's gozlerd.exe, so an earlier
  // gozler is unused.
  for I := 0 to GetArrayLength(Found) - 1 do
    if CleanUp(I) then
      if Found[I].IsGoz then
        RemoveGoz(I)
      else
        RemoveHandInstall(I);
end;

// Runs whenever Setup ends, also after Cancel while it copies the files.
procedure DeinitializeSetup;
var
  Code: Integer;
begin
  if not ServiceStopped then exit;
  Exec(ExpandConstant('{sys}\net.exe'), 'start {#ServiceName}', '', SW_HIDE,
    ewWaitUntilTerminated, Code);
  Log(Format('net start {#ServiceName}: code=%d', [Code]));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Error: String;
begin
  // After the person confirms the uninstall. Abort ends it without a
  // message.
  if CurUninstallStep = usAppMutexCheck then
  begin
    while not CloseWindow do
      if SuppressibleMsgBox(SetupMessage(msgUninstallAppRunningError), mbError,
        MB_OKCANCEL, IDCANCEL) <> IDOK then
        Abort;
    if SessionUser <> '' then
    begin
      Error := RemoveUserSettings;
      if Error <> '' then
        SuppressibleMsgBox(Error, mbError, MB_OK, IDOK);
    end;
  end;
  if CurUninstallStep = usUninstall then
  begin
    EndSearches;
    RemoveFolderFromPath(HKLM, EnvironmentKey, ExpandConstant('{app}'));
  end;
  if CurUninstallStep = usPostUninstall then
    RegDeleteKeyIncludingSubkeys(HKLM64, SettingsKey);
end;
