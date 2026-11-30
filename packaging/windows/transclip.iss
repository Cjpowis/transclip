; Transclip's Windows installer, built with Inno Setup 6 by the release
; workflow:
;
;   iscc /DAppVersion=0.3.0 /DExe=C:\path\to\transclip.exe
;        /DRuntime=C:\path\to\Microsoft.VC143.CRT packaging\windows\transclip.iss
;
; Three screens and no choices: Welcome, Installing, Ready. It installs, for
; the person running it (no administrator password):
;
;   - Transclip, on the desktop, in the Start menu and on PATH, with the
;     Microsoft C++ runtime files it needs (/DRuntime=folder; a new Windows
;     doesn't have them) in a Transclip.Runtime folder of their own, which
;     isn't on PATH: transclip.exe.manifest points Windows there for
;     transclip.exe alone, so no other program loads Transclip's copies
;   - yt-dlp, ffmpeg and Deno (which yt-dlp needs for YouTube), fetched by
;     Transclip itself (--fetch-tools-into) into a tools folder beside it,
;     from each project's own releases, every file checked against its
;     fingerprint. Not winget: a new Windows 10 doesn't have it.
;   - NVIDIA's speech model (about 650 MB), fetched the same way
;     (--fetch-model-into) into a models folder beside transclip.exe
;
; While those download, Skip download takes Cancel's place (Setup can't cancel
; by then): it finishes without what's left, and the last page says so.
;
; Uninstalling removes all of that.

#ifndef AppVersion
  #error Pass the version: /DAppVersion=x.y.z
#endif
#ifndef Exe
  #define Exe "..\..\target\release\transclip.exe"
#endif

; Speech model: where Transclip puts it, and its size for the progress bar.
#define Model "parakeet-unified-en-0.6b-int8"
#define ModelMB 663

[Setup]
AppId={{6B0E2F64-2E57-4C9A-8F33-5A0C6D1E9B47}
AppName=Transclip
AppVersion={#AppVersion}
AppVerName=Transclip {#AppVersion}
AppPublisher=Transclip
AppPublisherURL=https://cjpowis.github.io/transclip/
AppSupportURL=https://github.com/Cjpowis/transclip/issues
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Transclip
; Just for the person installing it: AppData\Local\Programs\Transclip.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Transclip
; Inno Setup 6 hides the Welcome page by default, and with no page before it
; insists on showing Ready to Install, so Welcome is switched on here.
DisableWelcomePage=no
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
WizardStyle=modern
WizardSizePercent=100
WizardImageFile=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-200.bmp
SetupIconFile=transclip.ico
UninstallDisplayIcon={app}\transclip.ico
UninstallDisplayName=Transclip
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1809, the first with winget.
MinVersion=10.0.17763
ChangesEnvironment=yes
; RedirectionGuard stops programs Setup starts from following links made
; without administrator rights (winget's links to yt-dlp, say, where someone
; installed it that way). It guards installers that write where other users
; can; this one writes only to the installing person's own folders, so it
; guards nothing here.
RedirectionGuard=no
; Installed over an older copy, the list of what uninstalling removes starts
; again rather than being added to. Setups from before the history removed the
; whole {localappdata}\transclip folder, and that entry, kept, would take
; transclip.db with it. The cost: a file only an older copy installed is left
; by uninstalling, so one that stops being installed goes in [InstallDelete].
; It can't help an older copy that's left where it was, by installing this one
; somewhere else with /DIR: that copy's uninstaller still takes the folder.
UninstallLogMode=overwrite
OutputBaseFilename=Transclip-Setup
Compression=lzma2
SolidCompression=yes

[Messages]
SetupWindowTitle=Transclip setup
WelcomeLabel1=Welcome to Transclip
WelcomeLabel2=Transclip gets the transcript of a YouTube video and puts it on your clipboard.%n%nSetup installs Transclip, the free helpers it needs (yt-dlp, ffmpeg and Deno), and NVIDIA's speech model, which writes out videos that have no captions.%n%nThat's about 850 MB to download, so it takes a few minutes.%n%nSpeech model made by NVIDIA, under the NVIDIA Open Model License.
ClickNext=
WizardInstalling=Installing
InstallingLabel=This takes a few minutes.
FinishedHeadingLabel=Transclip is ready
FinishedLabel=It's on your desktop and in the Start menu. You can also type transclip in Terminal.%n%nPaste a YouTube link and the transcript goes straight to your clipboard.
FinishedLabelNoIcons=It's on your desktop and in the Start menu. You can also type transclip in Terminal.%n%nPaste a YouTube link and the transcript goes straight to your clipboard.
ClickFinish=

[Dirs]
; Removed on uninstalling if it's empty, even though it was there already
; when installing over an older copy: with the uninstall list started afresh
; (UninstallLogMode above), nothing else would say to remove it then.
Name: "{app}"; Flags: uninsalwaysuninstall
; The same, for the same reason, for the runtime's own folder below.
Name: "{app}\Transclip.Runtime"; Flags: uninsalwaysuninstall

[InstallDelete]
; Runtime files an older copy left in {app} that another program was holding
; when they were moved out of the way (MoveOldRuntime below), now free.
Type: filesandordirs; Name: "{app}\Transclip.Runtime.old"; Check: TransclipsFolderBefore

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "transclip.exe.manifest"; DestDir: "{app}"; Flags: ignoreversion
#ifdef Runtime
; Microsoft's C++ runtime (msvcp140.dll and friends), which the speech engine
; is built with: Microsoft's "local deployment", with no administrator
; password, unlike its own runtime installer. Not beside transclip.exe: {app}
; is on PATH, and Windows looks along PATH for a DLL a program can't find
; elsewhere, so Microsoft's Copilot loaded Transclip's copies, and held them
; (then neither upgrading nor uninstalling could replace them). In a folder of
; their own, named in transclip.exe.manifest, only transclip.exe finds them.
; Just the files transclip.exe imports, the same ones Transclip.Runtime.manifest
; names (CI checks they agree): if the manifest names a file that isn't there,
; transclip.exe doesn't start.
Source: "{#Runtime}\vcruntime140.dll"; DestDir: "{app}\Transclip.Runtime"; Flags: ignoreversion
Source: "{#Runtime}\vcruntime140_1.dll"; DestDir: "{app}\Transclip.Runtime"; Flags: ignoreversion
Source: "{#Runtime}\msvcp140.dll"; DestDir: "{app}\Transclip.Runtime"; Flags: ignoreversion
Source: "{#Runtime}\msvcp140_1.dll"; DestDir: "{app}\Transclip.Runtime"; Flags: ignoreversion
Source: "Transclip.Runtime.manifest"; DestDir: "{app}\Transclip.Runtime"; Flags: ignoreversion
#else
  #error Pass the folder of Microsoft's C++ runtime DLLs: /DRuntime=...
#endif
Source: "transclip.ico"; DestDir: "{app}"; Flags: ignoreversion
; The public repo's licence (the private one, which builds test copies, has none).
#if FileExists(AddBackslash(SourcePath) + "..\..\LICENSE")
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
#endif

[Icons]
Name: "{autoprograms}\Transclip"; Filename: "{app}\transclip.exe"; IconFilename: "{app}\transclip.ico"; Comment: "YouTube transcripts straight to your clipboard"
Name: "{autodesktop}\Transclip"; Filename: "{app}\transclip.exe"; IconFilename: "{app}\transclip.ico"; Comment: "YouTube transcripts straight to your clipboard"

[Run]
Filename: "{app}\transclip.exe"; Description: "Open Transclip now"; Flags: postinstall nowait skipifsilent

[UninstallDelete]
; Transclip's own copies of yt-dlp, ffmpeg and Deno, and anything a cut-short
; download left, by the names only Transclip gives those (tools.rs); the tools
; folder only if that leaves it empty (installed with /DIR somewhere shared,
; it may hold other files).
Type: files; Name: "{app}\tools\yt-dlp.exe"
Type: files; Name: "{app}\tools\ffmpeg.exe"
Type: files; Name: "{app}\tools\ffprobe.exe"
Type: files; Name: "{app}\tools\deno.exe"
Type: files; Name: "{app}\tools\.transclip-*.part"
Type: filesandordirs; Name: "{app}\tools\.transclip-unzip-*"
Type: dirifempty; Name: "{app}\tools"
; Only Transclip's own model: a models folder already there (installed with
; /DIR somewhere shared) keeps anything else in it.
Type: filesandordirs; Name: "{app}\models\{#Model}"
Type: files; Name: "{app}\models\download-progress"
Type: dirifempty; Name: "{app}\models"
; Runtime files an older copy left that were moved out of PATH's way.
Type: filesandordirs; Name: "{app}\Transclip.Runtime.old"
; A speech model Transclip downloaded itself, and its notes (last error, the
; pause after YouTube says too many requests). Not transclip.db: the history of
; transcripts is the person's own, and is there if they install it again.
Type: filesandordirs; Name: "{localappdata}\transclip\models"
Type: files; Name: "{localappdata}\transclip\last-error"
Type: files; Name: "{localappdata}\transclip\captions-paused-until"
Type: dirifempty; Name: "{localappdata}\transclip"

[Code]
const
  { As character codes, so the script's encoding can't spoil them. }
  Tick = #$2713;
  Dots = #$2026;
  { The rows on the Installing screen. }
  RowTransclip = 0;
  RowYtDlp = 1;
  RowFfmpeg = 2;
  RowDeno = 3;
  RowModel = 4;

var
  Rows: array[0..4] of TNewStaticText;
  States: array[0..4] of TNewStaticText;
  Timer: LongWord;
  { Whether Transclip's folder is on PATH because Setup put it there. }
  PathIsOurs: Boolean;
  { Skip download: shown while downloading, where Cancel is otherwise. }
  SkipButton: TNewButton;
  Skipped: Boolean;
  { Set by Skip download. The running download waits on it (--stop-on). }
  StopEvent: LongWord;

function SetTimer(Wnd: LongWord; IDEvent, Elapse: LongWord; TimerFunc: LongWord): LongWord;
  external 'SetTimer@user32.dll stdcall';
function KillTimer(Wnd: LongWord; IDEvent: LongWord): BOOL;
  external 'KillTimer@user32.dll stdcall';
function EnableWindow(Wnd: LongWord; Enable: BOOL): BOOL;
  external 'EnableWindow@user32.dll stdcall';
function CreateEvent(Attributes: LongWord; ManualReset, InitialState: BOOL; Name: String): LongWord;
  external 'CreateEventW@kernel32.dll stdcall';
function SetEvent(Event: LongWord): BOOL;
  external 'SetEvent@kernel32.dll stdcall';
function GetCurrentProcessId: LongWord;
  external 'GetCurrentProcessId@kernel32.dll stdcall';

{ The Installing screen: one row per thing installed, as in the drawings. }
procedure AddRow(I: Integer; Name: String);
var
  Top: Integer;
begin
  Top := WizardForm.ProgressGauge.Top + WizardForm.ProgressGauge.Height + ScaleY(16) + I * ScaleY(24);
  Rows[I] := TNewStaticText.Create(WizardForm);
  Rows[I].Parent := WizardForm.InstallingPage;
  Rows[I].Left := WizardForm.ProgressGauge.Left;
  Rows[I].Top := Top;
  Rows[I].Caption := Name;
  States[I] := TNewStaticText.Create(WizardForm);
  States[I].Parent := WizardForm.InstallingPage;
  States[I].AutoSize := False;
  States[I].Alignment := taRightJustify;
  { The status column on the right, leaving the names the rest. }
  States[I].Left := WizardForm.ProgressGauge.Left + WizardForm.ProgressGauge.Width - ScaleX(150);
  States[I].Width := ScaleX(150);
  States[I].Top := Top;
  States[I].Caption := 'waiting';
  States[I].Font.Color := clGrayText;
end;

procedure SetRow(I: Integer; State: String);
begin
  States[I].Caption := State;
  WizardForm.Repaint;
end;

function StopEventName: String;
begin
  Result := 'Local\TransclipSetup-' + IntToStr(GetCurrentProcessId);
end;

{ What Transclip is started with for a download, so Skip download can stop it. }
function FetchInto(Option, Folder: String): String;
begin
  Result := Option + ' "' + ExpandConstant('{app}\') + Folder + '" --stop-on "' + StopEventName + '"';
end;

{ Stops the download that's running and skips any left; Transclip deletes
  what's half-downloaded, and Setup carries on to the last page. }
procedure SkipClick(Sender: TObject);
begin
  Skipped := True;
  SkipButton.Enabled := False;
  SkipButton.Caption := 'Stopping' + Dots;
  SetEvent(StopEvent);
end;

{ Setup's window is disabled while it waits for a program it started, so Skip
  download couldn't be clicked (nor the window moved). It's the only button on
  the Installing page, and closing the window does nothing then. }
procedure AllowClicks;
begin
  EnableWindow(WizardForm.Handle, True);
end;

procedure AddSkipButton;
begin
  SkipButton := TNewButton.Create(WizardForm);
  SkipButton.Parent := WizardForm.CancelButton.Parent;
  SkipButton.Caption := 'Skip download';
  SkipButton.Width := WizardForm.CalculateButtonWidth([SkipButton.Caption]);
  SkipButton.Height := WizardForm.CancelButton.Height;
  SkipButton.Top := WizardForm.CancelButton.Top;
  SkipButton.Left := WizardForm.CancelButton.Left + WizardForm.CancelButton.Width - SkipButton.Width;
  { It starts without the focus, and has no shortcut letter (which alone would
    press it), so it's only pressed on purpose: a click, or Tab and Space. }
  SkipButton.Visible := False;
  SkipButton.OnClick := @SkipClick;
end;

procedure InitializeWizard;
begin
  AddSkipButton;
  WizardForm.FilenameLabel.Visible := False;
  AddRow(RowTransclip, 'Transclip');
  AddRow(RowYtDlp, 'yt-dlp, which fetches videos');
  AddRow(RowFfmpeg, 'ffmpeg, which handles the sound');
  AddRow(RowDeno, 'Deno, which yt-dlp needs for YouTube');
  AddRow(RowModel, 'NVIDIA speech model');
end;

{ PATH lists, as stored: entries split on ';', compared ignoring case and a
  trailing backslash. }
function SameDir(A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Trim(A)), RemoveBackslashUnlessRoot(Trim(B))) = 0;
end;

function NextEntry(var List: String): String;
var
  P: Integer;
begin
  P := Pos(';', List);
  if P = 0 then
  begin
    Result := List;
    List := '';
  end
  else
  begin
    Result := Copy(List, 1, P - 1);
    Delete(List, 1, P);
  end;
end;

function OnPath(Dir: String): Boolean;
var
  Rest: String;
begin
  Result := False;
  if RegQueryStringValue(HKCU, 'Environment', 'Path', Rest) then
    while (Rest <> '') and not Result do
      Result := SameDir(NextEntry(Rest), Dir);
end;

{ PATH, for the person installing (HKCU), so typing transclip works. }
procedure AddToPath(Dir: String);
var
  Path: String;
begin
  if OnPath(Dir) then
    exit;
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Path := '';
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path + Dir);
end;

procedure RemoveFromPath(Dir: String);
var
  Path, Rest, Entry, Kept: String;
  Found: Boolean;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    exit;
  Rest := Path;
  Kept := '';
  Found := False;
  while Rest <> '' do
  begin
    Entry := NextEntry(Rest);
    if SameDir(Entry, Dir) then
      Found := True
    else if Entry <> '' then
    begin
      if Kept <> '' then
        Kept := Kept + ';';
      Kept := Kept + Entry;
    end;
  end;
  if not Found then
    exit;
  if Kept = '' then
    RegDeleteValue(HKCU, 'Environment', 'Path')
  else
    RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Kept);
end;

{ yt-dlp, ffmpeg and Deno: Transclip downloads them into tools, one after
  another, and this timer ticks each row off as its program arrives. }
function Tools: String;
begin
  Result := ExpandConstant('{app}\tools\');
end;

procedure ShowToolsProgress(Wnd: LongWord; Msg: LongWord; ID: LongWord; Time: LongWord);
begin
  AllowClicks;
  if FileExists(Tools + 'yt-dlp.exe') then
    States[RowYtDlp].Caption := Tick;
  if FileExists(Tools + 'ffmpeg.exe') and FileExists(Tools + 'ffprobe.exe') then
    States[RowFfmpeg].Caption := Tick
  else if FileExists(Tools + 'yt-dlp.exe') then
    States[RowFfmpeg].Caption := 'downloading' + Dots;
  if FileExists(Tools + 'deno.exe') then
    States[RowDeno].Caption := Tick
  else if FileExists(Tools + 'ffmpeg.exe') then
    States[RowDeno].Caption := 'downloading' + Dots;
end;

function ToolsThere: Boolean;
begin
  Result := FileExists(Tools + 'yt-dlp.exe') and FileExists(Tools + 'ffmpeg.exe') and
    FileExists(Tools + 'ffprobe.exe') and FileExists(Tools + 'deno.exe');
end;

procedure InstallTools;
var
  Code: Integer;
  Done, GiveUp: Boolean;
begin
  WizardForm.ProgressGauge.Style := npbstMarquee;
  repeat
    if not FileExists(Tools + 'yt-dlp.exe') then
      SetRow(RowYtDlp, 'downloading' + Dots);
    Timer := SetTimer(0, 0, 500, CreateCallback(@ShowToolsProgress));
    { Exec keeps the window responsive while it waits, so the timer runs. }
    Done := Exec(ExpandConstant('{app}\transclip.exe'), FetchInto('--fetch-tools-into', 'tools'),
      '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
    KillTimer(0, Timer);
    ShowToolsProgress(0, 0, 0, 0);
    if not Done then
    begin
      GiveUp := Skipped;
      if not GiveUp then
        GiveUp := SuppressibleMsgBox('Couldn''t finish downloading yt-dlp, ffmpeg and Deno. Check your internet connection, then click Retry.'#13#10#13#10 +
          'Cancel carries on without them; Transclip will say what''s missing when you use it.',
          mbError, MB_RETRYCANCEL, IDCANCEL) = IDCANCEL;
      if GiveUp then
      begin
        if not FileExists(Tools + 'yt-dlp.exe') then SetRow(RowYtDlp, 'not installed');
        if not FileExists(Tools + 'ffmpeg.exe') then SetRow(RowFfmpeg, 'not installed');
        if not FileExists(Tools + 'deno.exe') then SetRow(RowDeno, 'not installed');
        exit;
      end;
    end;
  until Done;
end;

{ The speech model: Transclip downloads it, and this timer shows how much has
  arrived, from the size of the files in its folder. }
function ModelBytes: Extended;
var
  F: TFindRec;
begin
  Result := 0;
  if FindFirst(ExpandConstant('{app}\models\{#Model}\*'), F) then
  try
    repeat
      if F.Attributes and FILE_ATTRIBUTE_DIRECTORY = 0 then
        Result := Result + F.SizeLow + F.SizeHigh * 4294967296.0;
    until not FindNext(F);
  finally
    FindClose(F);
  end;
end;

{ Every file of the model is in Dir (FILES in transcribe.rs). Transclip gives
  a file its name only once it's whole and checked. }
function ModelIn(Dir: String): Boolean;
begin
  Result := FileExists(Dir + '\tokenizer.model') and FileExists(Dir + '\vocab.txt') and
    FileExists(Dir + '\decoder_joint.onnx') and FileExists(Dir + '\encoder.onnx') and
    FileExists(Dir + '\encoder.int8.onnx.data');
end;

function ModelInstalled: Boolean;
begin
  Result := ModelIn(ExpandConstant('{app}\models\{#Model}'));
end;

{ Installed, or downloaded by Transclip itself when a video needed it. }
function ModelThere: Boolean;
begin
  Result := ModelInstalled or ModelIn(ExpandConstant('{localappdata}\transclip\models\{#Model}'));
end;

procedure ShowModelProgress(Wnd: LongWord; Msg: LongWord; ID: LongWord; Time: LongWord);
var
  MB: Integer;
  Note: AnsiString;
begin
  AllowClicks;
  { Transclip's note of the MB arrived: Windows doesn't update the size it
    lists for a file still being written, so ModelBytes alone would stand
    still while the biggest file downloads. }
  MB := -1;
  if LoadStringFromFile(ExpandConstant('{app}\models\download-progress'), Note) then
    MB := StrToIntDef(Trim(String(Note)), -1);
  if MB < 0 then
    MB := Round(ModelBytes / 1000000);
  if MB > {#ModelMB} then
    MB := {#ModelMB};
  WizardForm.ProgressGauge.Position := MB;
  States[RowModel].Caption := IntToStr(MB) + ' of 650 MB';
end;

{ Carry on without downloading the speech model. Any files that did arrive are
  no use on their own (Transclip only uses a complete set), so they don't
  stay. }
procedure LeaveModel;
begin
  if not ModelInstalled then
  begin
    DelTree(ExpandConstant('{app}\models\{#Model}'), True, True, True);
    DeleteFile(ExpandConstant('{app}\models\download-progress'));
    RemoveDir(ExpandConstant('{app}\models'));
  end;
  if ModelThere then
    SetRow(RowModel, Tick)
  else
    SetRow(RowModel, 'downloads when first needed');
end;

procedure InstallModel;
var
  Code: Integer;
  Done, GiveUp: Boolean;
begin
  if Skipped or ModelThere then
  begin
    LeaveModel;
    exit;
  end;
  WizardForm.ProgressGauge.Style := npbstNormal;
  WizardForm.ProgressGauge.Min := 0;
  WizardForm.ProgressGauge.Max := {#ModelMB};
  Done := False;
  repeat
    SetRow(RowModel, 'starting' + Dots);
    Timer := SetTimer(0, 0, 500, CreateCallback(@ShowModelProgress));
    { Exec keeps the window responsive while it waits, so the timer runs. }
    Done := Exec(ExpandConstant('{app}\transclip.exe'), FetchInto('--fetch-model-into', 'models'),
      '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
    KillTimer(0, Timer);
    if not Done then
    begin
      GiveUp := Skipped;
      if not GiveUp then
      begin
        SetRow(RowModel, 'stopped at ' + IntToStr(Round(ModelBytes / 1000000)) + ' of 650 MB');
        GiveUp := SuppressibleMsgBox('Couldn''t finish downloading NVIDIA''s speech model. Check your internet connection, then click Retry.'#13#10#13#10 +
          'Everything else is already installed, so only the speech model is left. Cancel finishes without it, and Transclip downloads it the first time it''s needed.',
          mbError, MB_RETRYCANCEL, IDCANCEL) = IDCANCEL;
      end;
      if GiveUp then
      begin
        LeaveModel;
        exit;
      end;
    end;
  until Done;
  WizardForm.ProgressGauge.Position := {#ModelMB};
  SetRow(RowModel, Tick);
end;

{ A folder that was on PATH before Transclip (installed with /DIR somewhere
  shared) stays on it afterwards, so whether Setup added it is remembered with
  the uninstall information. Setup replaces that each time it runs, so what it
  said last time is read before installing, and written back. }
function PathAddedBefore: Boolean;
begin
  Result := SameDir(GetPreviousData('AddedToPath', ''), ExpandConstant('{app}'));
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  if PathIsOurs then
    SetPreviousData(PreviousDataKey, 'AddedToPath', ExpandConstant('{app}'));
end;

{ Whether the install folder is one Transclip had before: the one a previous
  copy was installed in, or Transclip's own default folder (where an older
  uninstall may have left a runtime file another program was holding). Not a
  folder chosen with /DIR for the first time, where files with the runtime's
  names may be another program's. }
function TransclipsFolderBefore: Boolean;
var
  App: String;
begin
  App := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  Result := (CompareText(App, RemoveBackslashUnlessRoot(ExpandConstant('{autopf}\Transclip'))) = 0) or
    ((WizardForm.PrevAppDir <> '') and (CompareText(App, RemoveBackslashUnlessRoot(WizardForm.PrevAppDir)) = 0));
end;

{ Older copies put Microsoft's C++ runtime in the install folder, which is on
  PATH, where other programs could load it (see [Files]). Each file of it
  there goes: it's deleted, or if another program is holding it (Windows won't
  delete a DLL that's loaded, but will move it), moved into
  Transclip.Runtime.old, off PATH, which [InstallDelete] empties next time and
  uninstalling removes. Only in a folder Transclip had before, and by name
  only. Run once the new files are in, so a setup stopped before then leaves
  the old copy able to start. }
procedure MoveOldRuntime;
var
  Names: array[0..9] of String;
  App, Old, F, Moved: String;
  I: Integer;
begin
  if not TransclipsFolderBefore then
    Exit;
  Names[0] := 'vcruntime140.dll';
  Names[1] := 'vcruntime140_1.dll';
  Names[2] := 'vcruntime140_threads.dll';
  Names[3] := 'msvcp140.dll';
  Names[4] := 'msvcp140_1.dll';
  Names[5] := 'msvcp140_2.dll';
  Names[6] := 'msvcp140_atomic_wait.dll';
  Names[7] := 'msvcp140_codecvt_ids.dll';
  Names[8] := 'concrt140.dll';
  Names[9] := 'vccorlib140.dll';
  App := ExpandConstant('{app}');
  Old := App + '\Transclip.Runtime.old';
  for I := 0 to 9 do
  begin
    F := App + '\' + Names[I];
    if FileExists(F) then
      if not DeleteFile(F) then
      begin
        ForceDirectories(Old);
        Moved := Old + '\' + Names[I] + '.' + GetDateTimeString('yyyymmddhhnnsszzz', #0, #0);
        if RenameFile(F, Moved) then
          Log('Moved ' + Names[I] + ', which another program is holding, out of ' + App)
        else
          Log('Couldn''t delete or move ' + F);
      end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    PathIsOurs := PathAddedBefore or not OnPath(ExpandConstant('{app}'));
  if CurStep = ssPostInstall then
  begin
    MoveOldRuntime;
    AddToPath(ExpandConstant('{app}'));
    SetRow(RowTransclip, Tick);
    { By now Setup has turned Cancel off, so Skip download takes its place. }
    StopEvent := CreateEvent(0, True, False, StopEventName);
    WizardForm.CancelButton.Visible := False;
    SkipButton.Visible := StopEvent <> 0;
    InstallTools;
    InstallModel;
    SkipButton.Visible := False;
  end;
end;

{ The last page's text, and room for it above "Open Transclip now". }
procedure SetFinishedText(Text: String);
begin
  WizardForm.FinishedLabel.Caption := Text + #13#10#13#10;
  WizardForm.IncTopDecHeight(WizardForm.RunList, WizardForm.AdjustLabelHeight(WizardForm.FinishedLabel));
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  { Welcome is the only page before installing, so its button installs. }
  if CurPageID = wpWelcome then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
  if CurPageID = wpInstalling then
    SetRow(RowTransclip, 'installing' + Dots);
  { The last page, if something was skipped or couldn't be downloaded. }
  if (CurPageID = wpFinished) and not ToolsThere then
  begin
    WizardForm.FinishedHeadingLabel.Caption := 'Transclip is installed';
    SetFinishedText('It may not be able to fetch videos yet, as yt-dlp, ffmpeg or Deno didn''t download.'#13#10#13#10 +
      'To download them, run this setup again.');
    if WizardForm.RunList.Items.Count > 0 then
      WizardForm.RunList.Checked[0] := False;
  end
  else if (CurPageID = wpFinished) and not ModelThere then
    SetFinishedText(Trim(WizardForm.FinishedLabel.Caption) + #13#10#13#10 +
      'The speech model will download the first time a video needs it, or if you run this setup again.');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usUninstall) and PathAddedBefore then
    RemoveFromPath(ExpandConstant('{app}'));
end;
