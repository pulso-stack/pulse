; pulso.iss - Pulso installer for Windows (Inno Setup 6).
;
; Compiled only on GitHub Actions (ci.yml, as a check), never on a developer PC. Not released.
; CI passes:  /DAppVersion=1.2.3  /DPtUrl=<platform-tools zip>  /DPtSha256=<sha-256 of the zip>
;
; What the installer does (no administrator rights):
;   - copies the page and the scripts to %LOCALAPPDATA%\Programs\Pulso;
;   - creates the "Pulso" Start Menu shortcut (and, if ticked, desktop and startup shortcuts);
;   - if ticked, downloads adb (Android platform-tools) straight from Google, verifies its
;     SHA-256 and extracts it;
;   - at the end, opens Pulso (tray icon).
; adb is not shipped inside the installer because the Android SDK license does not allow
; redistribution.

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif
#ifndef PtUrl
  #error "Pass /DPtUrl=... (see tools/platform-tools.json)"
#endif
#ifndef PtSha256
  #error "Pass /DPtSha256=... (computed by CI)"
#endif
#ifndef RepoUrl
  #define RepoUrl "https://github.com/pulso-stack/pulse"
#endif

#define PowerShell "{sys}\WindowsPowerShell\v1.0\powershell.exe"
; Single quotes in the #define keep the doubled double-quotes intact for Inno.
#define OpenTray '-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File ""{app}\windows\tray.ps1""'

[Setup]
AppId={{6F4B7C1E-3A2D-4E8B-9C51-2B7A0D4E91F3}
AppName=Pulso
AppVersion={#AppVersion}
AppPublisher=Pulso
AppPublisherURL={#RepoUrl}
DefaultDirName={localappdata}\Programs\Pulso
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
SetupIconFile=..\assets\pulso.ico
UninstallDisplayIcon={app}\assets\pulso.ico
UninstallDisplayName=Pulso
OutputDir=..\dist
OutputBaseFilename=Pulso-{#AppVersion}-Windows-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "downloadadb"; Description: "Download the Android tools (adb) from Google. By ticking this you accept the Android SDK terms: developer.android.com/studio/terms"
Name: "startwithwindows"; Description: "Start Pulso when Windows starts"; Flags: checkedonce
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\index.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\windows\*.ps1"; DestDir: "{app}\windows"; Flags: ignoreversion
Source: "..\assets\pulso.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Pulso"; Filename: "{#PowerShell}"; Parameters: "{#OpenTray}"; WorkingDir: "{app}\windows"; IconFilename: "{app}\assets\pulso.ico"; Comment: "PC dashboard on your phone"; Flags: runminimized
Name: "{userdesktop}\Pulso"; Filename: "{#PowerShell}"; Parameters: "{#OpenTray}"; WorkingDir: "{app}\windows"; IconFilename: "{app}\assets\pulso.ico"; Tasks: desktopicon; Flags: runminimized

[Run]
; The startup shortcut is created by tray.ps1 itself (the same code the tray menu uses).
Filename: "{#PowerShell}"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\windows\tray.ps1"" -EnableStartupOnly"; Flags: runhidden waituntilterminated; Tasks: startwithwindows
Filename: "{#PowerShell}"; Parameters: "{#OpenTray}"; WorkingDir: "{app}\windows"; Description: "Open Pulso now"; Flags: postinstall nowait skipifsilent runhidden

[UninstallRun]
; Closes the tray icon, stops the dashboard, undoes the phone settings and stops Pulso's adb.
Filename: "{#PowerShell}"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\windows\stop.ps1"" -All"; Flags: runhidden waituntilterminated; RunOnceId: "StopPulso"

[UninstallDelete]
Type: filesandordirs; Name: "{app}\platform-tools"
Type: files; Name: "{app}\windows\pulso.log"
Type: files; Name: "{app}\windows\pulso.pid"
Type: files; Name: "{userstartup}\Pulso.lnk"

[Code]
var
  DownloadPage: TDownloadWizardPage;

procedure InitializeWizard;
begin
  DownloadPage := CreateDownloadPage('Downloading the Android tools',
    'adb comes straight from Google and its SHA-256 is verified before installing.', nil);
end;

// Downloads platform-tools before installing, when the task is ticked.
// The download is only accepted if its SHA-256 matches the value pinned at build time.
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpReady) and WizardIsTaskSelected('downloadadb') then
  begin
    DownloadPage.Clear;
    DownloadPage.Add('{#PtUrl}', 'platform-tools.zip', '{#PtSha256}');
    DownloadPage.Show;
    try
      try
        DownloadPage.Download;
      except
        if not DownloadPage.AbortedByUser then
          SuppressibleMsgBox('Could not download the Android tools: ' + GetExceptionMessage + #13#10#13#10 +
            'Check your internet connection and try again, or untick that option.', mbCriticalError, MB_OK, IDOK);
        Result := False;
      end;
    finally
      DownloadPage.Hide;
    end;
  end;
end;

// Upgrade: close a running Pulso (tray icon, dashboard and adb) before replacing files.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  StopScript: String;
begin
  Result := '';
  StopScript := ExpandConstant('{app}\windows\stop.ps1');
  if FileExists(StopScript) then
    Exec(ExpandConstant('{#PowerShell}'), '-NoProfile -ExecutionPolicy Bypass -File "' + StopScript + '" -All',
      '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// After the files are copied: extract the downloaded adb and tell the user if it fails.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('downloadadb') then
  begin
    WizardForm.StatusLabel.Caption := 'Extracting the Android tools...';
    if not Exec(ExpandConstant('{#PowerShell}'),
        '-NoProfile -ExecutionPolicy Bypass -File "' + ExpandConstant('{app}\windows\extract-adb.ps1') +
        '" -Zip "' + ExpandConstant('{tmp}\platform-tools.zip') + '" -Destination "' + ExpandConstant('{app}') + '"',
        '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      SuppressibleMsgBox('Could not extract the Android tools (code ' + IntToStr(Code) + ').' + #13#10 +
        'Pulso was installed, but it will not find the phone. Run the installer again to retry.',
        mbError, MB_OK, IDOK);
  end;
end;
