; CVS Desk installer.
;
; One package covers both install modes, the way Git for Windows does: run it normally and
; it installs for the current account under %LOCALAPPDATA%\Programs; choose "Install for
; all users" (or start it with /ALLUSERS) and it asks for administrator approval and
; installs under Program Files for every account.
;
; Built by the release workflow:
;   ISCC.exe installer\cvsdesk.iss /DAppVersion=0.1.2 /DAppVersionNumeric=0.1.2.0
; The files it packages are staged in dist\stage by the same workflow; portable.txt is
; deliberately not one of them, because an installed copy keeps its settings in %APPDATA%.

#define AppName "CVS Desk"
#define AppPublisher "woolsen"
#define AppUrl "https://github.com/woolsen/cvs-desk"
#define AppId "{{7E2C1F0A-6B3D-4A5E-9C8D-2F4B6A1C9D37}"

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef AppVersionNumeric
  #define AppVersionNumeric "0.0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\stage"
#endif

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}
AppUpdatesURL={#AppUrl}/releases/latest
VersionInfoVersion={#AppVersionNumeric}
VersionInfoProductName={#AppName}
DefaultDirName={autopf}\CVSDesk
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\cvsdesk.exe
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=cvsdesk-v{#AppVersion}-windows-x64-setup
SetupIconFile=..\assets\cvsdesk.ico
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Both modes: no elevation unless the reader asks for all users (or /ALLUSERS is passed).
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=no
UsePreviousAppDir=yes
UsePreviousTasks=yes
AllowNoIcons=yes
WizardStyle=modern

[Tasks]
Name: "addtopath"; Description: "Add CVS Desk to PATH (the cvs command in new terminals)"; GroupDescription: "Command line:"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\cvsdesk.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\cvs.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\third-party-licenses.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\docs\screenshots\*.png"; DestDir: "{app}\docs\screenshots"; Flags: ignoreversion
Source: "{#SourceDir}\assets\cvsdesk-256.png"; DestDir: "{app}\assets"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\cvsdesk.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\cvsdesk.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\cvsdesk.exe"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
function PathKey(const Root: Integer): string;
begin
  if Root = HKLM then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

{ One PATH entry without its quotes and without a trailing separator, so two spellings of
  the same folder compare equal. }
function TrimEntry(const Entry: string): string;
begin
  Result := Trim(Entry);
  if (Length(Result) >= 2) and (Result[1] = '"') and (Result[Length(Result)] = '"') then
    Result := Copy(Result, 2, Length(Result) - 2);
  while (Length(Result) > 3) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

function SameEntry(const Left, Right: string): Boolean;
begin
  Result := CompareText(TrimEntry(Left), TrimEntry(Right)) = 0;
end;

function PathContains(const Value, Dir: string): Boolean;
var
  Rest, Item: string;
  Separator: Integer;
begin
  Rest := Value;
  while True do
  begin
    Separator := Pos(';', Rest);
    if Separator = 0 then
    begin
      Item := Rest;
      Rest := '';
    end
    else
    begin
      Item := Copy(Rest, 1, Separator - 1);
      Rest := Copy(Rest, Separator + 1, Length(Rest) - Separator);
    end;
    if (Item <> '') and SameEntry(Item, Dir) then
    begin
      Result := True;
      Exit;
    end;
    if Separator = 0 then
      Break;
  end;
  Result := False;
end;

function WithoutEntry(const Value, Dir: string): string;
var
  Rest, Item, Kept: string;
  Separator: Integer;
begin
  Kept := '';
  Rest := Value;
  while True do
  begin
    Separator := Pos(';', Rest);
    if Separator = 0 then
    begin
      Item := Rest;
      Rest := '';
    end
    else
    begin
      Item := Copy(Rest, 1, Separator - 1);
      Rest := Copy(Rest, Separator + 1, Length(Rest) - Separator);
    end;
    if (Item <> '') and (not SameEntry(Item, Dir)) then
    begin
      if Kept <> '' then
        Kept := Kept + ';';
      Kept := Kept + Item;
    end;
    if Separator = 0 then
      Break;
  end;
  Result := Kept;
end;

procedure AddToPath(const Dir: string);
var
  Root: Integer;
  Value: string;
begin
  if IsAdminInstallMode then
    Root := HKLM
  else
    Root := HKCU;
  if not RegQueryStringValue(Root, PathKey(Root), 'Path', Value) then
    Value := '';
  if PathContains(Value, Dir) then
    Exit;
  if (Value <> '') and (Value[Length(Value)] <> ';') then
    Value := Value + ';';
  Value := Value + Dir;
  { RegWriteStringValue keeps an existing REG_EXPAND_SZ value as REG_EXPAND_SZ, so
    %SystemRoot% and the other variables in PATH are not turned into literal text. }
  if not RegWriteStringValue(Root, PathKey(Root), 'Path', Value) then
    MsgBox('CVS Desk could not add its folder to PATH. Add "' + Dir +
      '" to PATH yourself, or run the installer again as an administrator.',
      mbError, MB_OK);
end;

procedure RemoveFromPath(const Root: Integer; const Dir: string);
var
  Value, Kept: string;
begin
  if not RegQueryStringValue(Root, PathKey(Root), 'Path', Value) then
    Exit;
  Kept := WithoutEntry(Value, Dir);
  if Kept <> Value then
    RegWriteStringValue(Root, PathKey(Root), 'Path', Kept);
end;

{ An uninstall or a changed answer may run in the other install mode, so both hives are
  cleaned. A write the account may not make simply fails and changes nothing. }
procedure RemoveFromBoth(const Dir: string);
begin
  RemoveFromPath(HKCU, Dir);
  RemoveFromPath(HKLM, Dir);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if IsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}'))
    else
      RemoveFromBoth(ExpandConstant('{app}'));
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveFromBoth(ExpandConstant('{app}'));
  end;
end;
