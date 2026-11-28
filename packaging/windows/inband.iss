; The Windows installer of InBand: for the current user, without administrator rights.
;
; iscc /DAppVersion=2.1.0 /DBinary=C:\path\inband.exe /O<output directory> inband.iss
; With /DSign, it also needs /Sinband=<sign command>, and the uninstaller is signed too.
;
; Silent use: InBand-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
;             unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART [/PURGE=1]
; /PURGE=1 also removes the data (tokens, configuration, mail). Exit code 10 of the setup: the
; files are installed, but `inband install` failed.

#ifndef AppVersion
  #error AppVersion is not set
#endif
#ifndef Binary
  #error Binary is not set
#endif
; The numeric part of the version: the file properties of Windows take no "-rc1".
#if Pos("-", AppVersion) > 0
  #define NumericVersion Copy(AppVersion, 1, Pos("-", AppVersion) - 1)
#else
  #define NumericVersion AppVersion
#endif

[Setup]
; Never change the AppId: an upgrade finds the installed version by it.
AppId={{7C2E4B0A-93D5-4F0E-8E57-1B6A2D9C4F31}
AppName=InBand
AppVersion={#AppVersion}
AppVerName=InBand {#AppVersion}
AppPublisher=InBand
AppPublisherURL=https://github.com/Melow-code/InBand
VersionInfoVersion={#NumericVersion}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={localappdata}\Programs\inband
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayName=InBand
UninstallDisplayIcon={app}\inband.exe
OutputBaseFilename=InBand-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=yes
; The running daemon and shims keep the old binary (see KeepOldBinary).
CloseApplications=no
RestartApplications=no
#ifdef Sign
SignTool=inband
SignedUninstaller=yes
#endif

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "inband.exe"; Flags: ignoreversion; BeforeInstall: KeepOldBinary

[UninstallDelete]
Type: files; Name: "{app}\inband.old"

[Code]
const
  ExitInstallFailed = 10;
  EnvironmentKey = 'Environment';

var
  InstallFailed: Boolean;
  ReportPage: TOutputMsgMemoWizardPage;

function Binary: String;
begin
  Result := ExpandConstant('{app}\inband.exe');
end;

function OldBinary: String;
begin
  Result := ExpandConstant('{app}\inband.old');
end;

{ Removes a file. Windows can hold a program for a moment after its end. }
function Removed(const Path: String): Boolean;
var
  Tries: Integer;
begin
  for Tries := 1 to 10 do
  begin
    Result := not FileExists(Path) or DeleteFile(Path);
    if Result then
      Exit;
    Sleep(500);
  end;
end;

{ Runs inband with Params. Returns whether it succeeded. Report gets its output. }
function RunInband(const Params: String; var Report: String): Boolean;
var
  Code, I: Integer;
  Output: TExecOutput;
begin
  Result := False;
  Report := '';
  try
    if ExecAndCaptureOutput(Binary, Params, ExpandConstant('{app}'), SW_SHOWNORMAL,
      ewWaitUntilTerminated, Code, Output) then
    begin
      Result := Code = 0;
      for I := 0 to GetArrayLength(Output.StdOut) - 1 do
        Report := Report + Output.StdOut[I] + #13#10;
      for I := 0 to GetArrayLength(Output.StdErr) - 1 do
        Report := Report + Output.StdErr[I] + #13#10;
    end
    else
      Report := 'cannot run ' + Binary + ': ' + SysErrorMessage(Code);
  except
    Report := 'cannot run ' + Binary + ': ' + GetExceptionMessage;
  end;
  Log('inband ' + Params + #13#10 + Report);
end;

{ The kind of a registry value: the functions of Inno Setup do not tell REG_SZ from REG_EXPAND_SZ. }
function RegGetValue(Key: Cardinal; SubKey, Value: String; Flags: Cardinal; var Kind: Cardinal;
  Data, Size: Cardinal): Integer;
  external 'RegGetValueW@advapi32.dll stdcall';

{ Finds the directory of the application in the Path of the user: the last entry of it, from Start,
  with Count characters. }
function FindApp(const Path: String; var Start, Count: Integer): Boolean;
var
  Rest, Part: String;
  Offset, Split: Integer;
begin
  Result := False;
  Rest := Path;
  Offset := 1;
  while Rest <> '' do
  begin
    Split := Pos(';', Rest);
    if Split = 0 then
      Split := Length(Rest) + 1;
    Part := Copy(Rest, 1, Split - 1);
    if CompareText(RemoveBackslashUnlessRoot(Part), ExpandConstant('{app}')) = 0 then
    begin
      Result := True;
      Start := Offset;
      Count := Length(Part);
    end;
    Rest := Copy(Rest, Split + 1, Length(Rest));
    Offset := Offset + Split;
  end;
end;

{ Reads the Path of the user. Returns False when it exists, or can exist, and cannot be read. }
function ReadPath(var Path: String; var Exists: Boolean): Boolean;
var
  Names: TArrayOfString;
  I: Integer;
begin
  Path := '';
  Exists := False;
  Result := RegGetValueNames(HKCU, EnvironmentKey, Names);
  if not Result then
    Exit;
  for I := 0 to GetArrayLength(Names) - 1 do
    if CompareText(Names[I], 'Path') = 0 then
    begin
      Exists := True;
      Result := RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Path);
      Exit;
    end;
end;

{ Writes the Path of the user. A value that exists keeps its kind. }
function WritePath(const Path: String): Boolean;
var
  Kind: Cardinal;
begin
  Kind := 0;
  if (RegGetValue($80000001 { HKEY_CURRENT_USER }, EnvironmentKey, 'Path',
    $1000FFFF { any kind, not expanded }, Kind, 0, 0) = 0) and (Kind = 1 { REG_SZ }) then
    Result := RegWriteStringValue(HKCU, EnvironmentKey, 'Path', Path)
  else
    Result := RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Path);
end;

{ Returns False when the Path stays as it is, without the directory of the application.

  The rest of the value keeps each byte: ";directory" goes behind it, also behind a last ";", or
  the directory alone makes a value that did not exist. So RemoveFromPath gives the value of before
  back. WINDOWS_PATH in src/service.rs has the same rules. }
function AddToPath: Boolean;
var
  Path: String;
  Exists: Boolean;
  Start, Count: Integer;
begin
  Result := ReadPath(Path, Exists);
  if not Result then
  begin
    Log('cannot read the Path of the user: left untouched');
    Exit;
  end;
  if FindApp(Path, Start, Count) then
    Exit;
  if Exists then
    Path := Path + ';';
  Result := WritePath(Path + ExpandConstant('{app}'));
  if not Result then
    Log('cannot change the Path of the user');
end;

procedure RemoveFromPath;
var
  Path: String;
  Start, Count: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Path) then
    Exit;
  if not FindApp(Path, Start, Count) then
    Exit;
  if Count = Length(Path) then
  begin
    RegDeleteValue(HKCU, EnvironmentKey, 'Path');
    Exit;
  end;
  { The entry goes with the ";" before it. The first entry has only one behind it. }
  if Start > 1 then
    Start := Start - 1;
  Delete(Path, Start, Count + 1);
  WritePath(Path);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FileExists(Binary) and not Removed(OldBinary) then
    Result := 'A previous version of InBand still runs. Close your agents (Claude Code, Codex, ' +
      'OpenCode), then run this setup again.';
end;

{ Windows does not overwrite a program that runs, but it can rename it. }
procedure KeepOldBinary;
begin
  if FileExists(Binary) and not RenameFile(Binary, OldBinary) then
    Log('cannot rename ' + Binary);
end;

procedure DeinitializeSetup;
begin
  { The copy of the new binary failed: put the previous one back. }
  try
    if FileExists(OldBinary) and not FileExists(Binary) then
      RenameFile(OldBinary, Binary);
  except
    { The setup ended before it had a directory. }
  end;
end;

procedure InitializeWizard;
begin
  ReportPage := CreateOutputMsgMemoPage(wpInstalling, 'InBand is connected to your agents',
    'What the installation did, and what you still have to do.', '', '');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Report: String;
  OnPath: Boolean;
begin
  if CurStep <> ssPostInstall then
    Exit;
  OnPath := AddToPath;
  InstallFailed := not RunInband('install --binary "' + Binary + '"', Report);
  if not OnPath then
    Report := Report + #13#10 + 'Your Path did not change. Add this directory to it: ' +
      ExpandConstant('{app}') + #13#10;
  ReportPage.RichEditViewer.Text := Report;
  if InstallFailed then
  begin
    ReportPage.Caption := 'InBand is not completely installed';
    ReportPage.Description := 'A step failed. Correct the cause, then run: inband install --binary "' +
      Binary + '"';
  end;
  { The daemon now runs the new binary. An agent that runs keeps the old one until its end. }
  DeleteFile(OldBinary);
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if InstallFailed then
    Result := ExitInstallFailed;
end;

{ Asks whether the data goes too. Aborts the uninstall when the user cancels. }
function AskPurge: Boolean;
var
  Form: TSetupForm;
  Text: TNewStaticText;
  Check: TNewCheckBox;
  OK, Cancel: TNewButton;
begin
  Form := CreateCustomForm(ScaleX(420), ScaleY(150), False, False);
  try
    Form.Caption := 'Uninstall InBand';

    Text := TNewStaticText.Create(Form);
    Text.Parent := Form;
    Text.SetBounds(ScaleX(16), ScaleY(16), Form.ClientWidth - ScaleX(32), ScaleY(40));
    Text.AutoSize := False;
    Text.WordWrap := True;
    Text.Caption := 'Close your agents (Claude Code, Codex, OpenCode) first. Your data stays on ' +
      'this computer unless you check the box.';

    Check := TNewCheckBox.Create(Form);
    Check.Parent := Form;
    Check.SetBounds(ScaleX(16), ScaleY(66), Form.ClientWidth - ScaleX(32), ScaleY(20));
    Check.Caption := 'Also remove my data (tokens, configuration, mail, logs)';
    Check.Checked := False;

    OK := TNewButton.Create(Form);
    OK.Parent := Form;
    OK.SetBounds(Form.ClientWidth - ScaleX(16 + 90 + 8 + 90), ScaleY(110), ScaleX(90), ScaleY(25));
    OK.Caption := 'Uninstall';
    OK.ModalResult := mrOk;
    OK.Default := True;

    Cancel := TNewButton.Create(Form);
    Cancel.Parent := Form;
    Cancel.SetBounds(Form.ClientWidth - ScaleX(16 + 90), ScaleY(110), ScaleX(90), ScaleY(25));
    Cancel.Caption := 'Cancel';
    Cancel.ModalResult := mrCancel;
    Cancel.Cancel := True;

    if Form.ShowModal <> mrOk then
      Abort;
    Result := Check.Checked;
  finally
    Form.Free;
  end;
end;

{ `inband uninstall` with a retry. The uninstall aborts when it does not succeed, so the entry in
  the Apps list stays for another try. }
procedure Disconnect(const Params: String);
var
  Report: String;
begin
  while FileExists(Binary) do
  begin
    if RunInband(Params, Report) then
    begin
      { The binary is the last to go: another try needs it. }
      if Removed(OldBinary) and Removed(Binary) then
        Exit;
      Report := 'InBand is in use. Close your agents (Claude Code, Codex, OpenCode).';
      Log(Report);
    end;
    if SuppressibleMsgBox('InBand is not removed yet.' + #13#10#13#10 + Report, mbError,
      MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
      Abort;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Purge: Boolean;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if UninstallSilent then
    Purge := ExpandConstant('{param:PURGE|0}') = '1'
  else
    Purge := AskPurge;
  if Purge then
    Disconnect('uninstall --purge')
  else
    Disconnect('uninstall');
  RemoveFromPath;
end;
