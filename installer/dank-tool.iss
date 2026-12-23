; dank-tool v4 — Inno Setup 7.1.1 Installer Script
#ifndef MyAppVersion
  #define MyAppVersion "4.0.0"
#endif

#define MyAppName "dank-tool"
#define MyAppExeName "dank-tool.exe"
#define MyAppPublisher "Dankware"
#define MyAppURL "https://github.com/SirDank/dank.tool"
#define DiscordInvite "https://dankware.alwaysdata.net/discord"
#define YoutubeChannel "https://dankware.alwaysdata.net/youtube"

[Setup]
AppId={{ACFED132-AD87-4CCD-81C4-C4C4FCDAF642}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Installer
VersionInfoCopyright=Copyright (C) 2026 SirDank
AppMutex=DankToolAppMutex,Global\DankToolAppMutex
SetupMutex=DankToolSetupMutex,Global\DankToolSetupMutex
DefaultDirName={autopf64}\{#MyAppName}
UsePreviousAppDir=yes
DefaultGroupName={#MyAppName}
DisableWelcomePage=no
DisableProgramGroupPage=yes
UsePreviousLanguage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern dynamic
WizardImageFile=assets\wizard-banner.png
WizardImageFileDynamicDark=assets\wizard-banner.png
WizardSmallImageFile=assets\wizard-small.png
WizardSmallImageFileDynamicDark=assets\wizard-small.png
PrivilegesRequired=admin
CloseApplications=yes
RestartApplications=yes
RedirectionGuard=yes
Compression=lzma2/ultra64
SolidCompression=yes
LicenseFile=..\LICENSE.txt
SetupIconFile=..\assets\dankware.ico
OutputDir=..\dist
OutputBaseFilename=dank-tool-setup-{#MyAppVersion}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "italian"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"
Name: "polish"; MessagesFile: "compiler:Languages\Polish.isl"
; Note: Inno Setup 7 does not ship Vietnamese.isl; installer falls back to English for `vi`.

[CustomMessages]
GithubHint=Star the GitHub repo!
DiscordHint=Join the Discord server!
YoutubeHint=Subscribe!

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "Add dank-tool to system PATH for CLI usage"; GroupDescription: "CLI:"; Flags: unchecked

[Files]
; Social icon buttons (extracted to {tmp} only while wizard runs)
Source: "assets\github.bmp"; Flags: dontcopy
Source: "assets\discord.bmp"; Flags: dontcopy
Source: "assets\youtube.bmp"; Flags: dontcopy
; App payload
Source: "..\target\release\dank-tool.exe"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "..\assets\dankware.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\dankware.ico"; AppUserModelID: "Dankware.DankTool"
Name: "{autoprograms}\{#MyAppName}\{cm:ProgramOnTheWeb,{#MyAppName}}"; Filename: "{#MyAppURL}"
Name: "{autoprograms}\{#MyAppName}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\dankware.ico"; Tasks: desktopicon

[InstallDelete]
; Legacy v3 executable & shortcuts (replaced by dank-tool.exe).
Type: files; Name: "{app}\dank.tool.exe"
Type: files; Name: "{autoprograms}\dank.tool.lnk"
Type: files; Name: "{autodesktop}\dank.tool.lnk"
Type: filesandordirs; Name: "{autoprograms}\dank.tool"
; Exact Nuitka v3.2.9 .dist artifacts — preserves {app}\__local_modules__ and never touches {localappdata}\Dankware.
Type: filesandordirs; Name: "{app}\aiohttp"
Type: filesandordirs; Name: "{app}\aioquic"
Type: filesandordirs; Name: "{app}\certifi"
Type: filesandordirs; Name: "{app}\charset_normalizer"
Type: filesandordirs; Name: "{app}\cryptography"
Type: filesandordirs; Name: "{app}\direct"
Type: filesandordirs; Name: "{app}\etc"
Type: filesandordirs; Name: "{app}\frozenlist"
Type: filesandordirs; Name: "{app}\gevent"
Type: filesandordirs; Name: "{app}\greenlet"
Type: filesandordirs; Name: "{app}\jaraco"
Type: filesandordirs; Name: "{app}\lxml"
Type: filesandordirs; Name: "{app}\models"
Type: filesandordirs; Name: "{app}\msgpack"
Type: filesandordirs; Name: "{app}\multidict"
Type: filesandordirs; Name: "{app}\numpy"
Type: filesandordirs; Name: "{app}\numpy.libs"
Type: filesandordirs; Name: "{app}\panda3d"
Type: filesandordirs; Name: "{app}\PIL"
Type: filesandordirs; Name: "{app}\propcache"
Type: filesandordirs; Name: "{app}\psutil"
Type: filesandordirs; Name: "{app}\pylsqpack"
Type: filesandordirs; Name: "{app}\tcl"
Type: filesandordirs; Name: "{app}\tcl8"
Type: filesandordirs; Name: "{app}\tk"
Type: filesandordirs; Name: "{app}\tornado"
Type: filesandordirs; Name: "{app}\ursina"
Type: filesandordirs; Name: "{app}\winsdk"
Type: filesandordirs; Name: "{app}\yarl"
Type: filesandordirs; Name: "{app}\zope"
Type: filesandordirs; Name: "{app}\zstandard"
Type: filesandordirs; Name: "{app}\__assets__"
Type: filesandordirs; Name: "{app}\__modules__"
Type: filesandordirs; Name: "{app}\__src__"
Type: files; Name: "{app}\avcodec-55.dll"
Type: files; Name: "{app}\avformat-55.dll"
Type: files; Name: "{app}\avutil-52.dll"
Type: files; Name: "{app}\cg.dll"
Type: files; Name: "{app}\cgd3d9.dll"
Type: files; Name: "{app}\cggl.dll"
Type: files; Name: "{app}\d3dx9_43.dll"
Type: files; Name: "{app}\dankware.vsf"
Type: files; Name: "{app}\dankware_*.wav"
Type: files; Name: "{app}\fmodex64.dll"
Type: files; Name: "{app}\github_api.json"
Type: files; Name: "{app}\libcrypto-3.dll"
Type: files; Name: "{app}\libffi-8.dll"
Type: files; Name: "{app}\libp3*.dll"
Type: files; Name: "{app}\libpanda*.dll"
Type: files; Name: "{app}\libssl-3.dll"
Type: files; Name: "{app}\msvcp140.dll"
Type: files; Name: "{app}\*.pyd"
Type: files; Name: "{app}\python3.dll"
Type: files; Name: "{app}\python312.dll"
Type: files; Name: "{app}\pythoncom312.dll"
Type: files; Name: "{app}\pywintypes312.dll"
Type: files; Name: "{app}\red.png"
Type: files; Name: "{app}\settings.json"
Type: files; Name: "{app}\start.mp3"
Type: files; Name: "{app}\stop.mp3"
Type: files; Name: "{app}\swresample-0.dll"
Type: files; Name: "{app}\swscale-2.dll"
Type: files; Name: "{app}\tcl86t.dll"
Type: files; Name: "{app}\tk86t.dll"
Type: files; Name: "{app}\VclStylesInno.dll"
Type: files; Name: "{app}\vcruntime140.dll"
Type: files; Name: "{app}\vcruntime140_1.dll"
Type: files; Name: "{app}\zlib1.dll"

[Registry]
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{cmd}"; Parameters: "/C taskkill /f /t /im {#MyAppExeName} >nul 2>&1"; Flags: runhidden; RunOnceId: "StopDankTool"

[Code]
function InitializeSetup(): Boolean;
var
  Retries: Integer;
begin
  // Poll briefly so a self-updating dank-tool.exe (or legacy v3 dank.tool.exe) finishes exiting cleanly.
  for Retries := 0 to 24 do
  begin
    if not CheckForMutexes('DankToolAppMutex,Global\DankToolAppMutex') then
      break;
    Sleep(200);
  end;
  Result := True;
end;

function NeedsAddPath(Param: String): Boolean;
var
  OrigPath, Target, Entry, Rest: String;
  SepPos: Integer;
begin
  if not RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', 'Path', OrigPath) then
  begin
    Result := True;
    exit;
  end;
  Target := Uppercase(RemoveBackslashUnlessRoot(Trim(Param)));
  Rest := OrigPath + ';';
  Result := True;
  while Length(Rest) > 0 do
  begin
    SepPos := Pos(';', Rest);
    if SepPos = 0 then
      Break;
    Entry := Uppercase(RemoveBackslashUnlessRoot(Trim(Copy(Rest, 1, SepPos - 1))));
    Delete(Rest, 1, SepPos);
    if Entry = Target then
    begin
      Result := False;
      exit;
    end;
  end;
end;

procedure GithubClick(Sender: TObject);
var
  ErrorCode: Integer;
begin
  ShellExecAsOriginalUser('open', '{#MyAppURL}', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;

procedure DiscordClick(Sender: TObject);
var
  ErrorCode: Integer;
begin
  ShellExecAsOriginalUser('open', '{#DiscordInvite}', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;

procedure YoutubeClick(Sender: TObject);
var
  ErrorCode: Integer;
begin
  ShellExecAsOriginalUser('open', '{#YoutubeChannel}', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;

<event('InitializeWizard')>
procedure ButtonsInitializeWizard;
var
  ImageFileName: String;
  GithubImage, DiscordImage, YoutubeImage: TBitmapImage;
  BevelTop: Integer;
begin
  if WizardSilent then
    Exit;

  BevelTop := WizardForm.Bevel.Top;

  ImageFileName := ExpandConstant('{tmp}\github.bmp');
  ExtractTemporaryFile(ExtractFileName(ImageFileName));
  GithubImage := TBitmapImage.Create(WizardForm);
  GithubImage.AutoSize := True;
  GithubImage.Bitmap.LoadFromFile(ImageFileName);
  GithubImage.Hint := CustomMessage('GithubHint');
  GithubImage.ShowHint := True;
  GithubImage.Anchors := [akLeft, akBottom];
  GithubImage.Top := BevelTop + (WizardForm.ClientHeight - BevelTop - GithubImage.Bitmap.Height) div 2;
  GithubImage.Left := GithubImage.Top - BevelTop;
  GithubImage.Cursor := crHand;
  GithubImage.OnClick := @GithubClick;
  GithubImage.Parent := WizardForm;

  ImageFileName := ExpandConstant('{tmp}\discord.bmp');
  ExtractTemporaryFile(ExtractFileName(ImageFileName));
  DiscordImage := TBitmapImage.Create(WizardForm);
  DiscordImage.AutoSize := True;
  DiscordImage.Bitmap.LoadFromFile(ImageFileName);
  DiscordImage.Hint := CustomMessage('DiscordHint');
  DiscordImage.ShowHint := True;
  DiscordImage.Anchors := [akLeft, akBottom];
  DiscordImage.Top := GithubImage.Top;
  DiscordImage.Left := GithubImage.Left + GithubImage.Width + ScaleX(8);
  DiscordImage.Cursor := crHand;
  DiscordImage.OnClick := @DiscordClick;
  DiscordImage.Parent := WizardForm;

  ImageFileName := ExpandConstant('{tmp}\youtube.bmp');
  ExtractTemporaryFile(ExtractFileName(ImageFileName));
  YoutubeImage := TBitmapImage.Create(WizardForm);
  YoutubeImage.AutoSize := True;
  YoutubeImage.Bitmap.LoadFromFile(ImageFileName);
  YoutubeImage.Hint := CustomMessage('YoutubeHint');
  YoutubeImage.ShowHint := True;
  YoutubeImage.Anchors := [akLeft, akBottom];
  YoutubeImage.Top := GithubImage.Top;
  YoutubeImage.Left := DiscordImage.Left + DiscordImage.Width + ScaleX(8);
  YoutubeImage.Cursor := crHand;
  YoutubeImage.OnClick := @YoutubeClick;
  YoutubeImage.Parent := WizardForm;
end;
