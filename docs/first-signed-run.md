# First signed run: owner checklist

The maintainer's PC runs Smart App Control (SAC), so the first time Pulso runs there is the first
**signed** release (`v0.1.0`). This checklist turns that run into evidence. Do it in order and
write the result of each step (OK / problem + what you saw) into the backlog. Nothing here needs
administrator rights.

Before any command that changes the phone, read what it does and how to undo it (given next to
each command).

## 0. Before you start

- [ ] The release `v0.1.0` is on the [Releases page](https://github.com/pulso-stack/pulse/releases)
      and the `sign-windows` and `verify-windows` jobs of its release run are green.
- [ ] The older script version is not running: quit it from its tray icon, or run
      `powershell -ExecutionPolicy Bypass -File .\windows\stop.ps1 -All` in the checkout.
- [ ] SAC is still **On** (Windows Security > App & browser control > Smart App Control).
- [ ] Note the time (the event log check in step 8 starts from it).

## 1. Download and verify

- [ ] Download `Pulso-0.1.0-Windows-Setup.exe` and `SHA256SUMS.txt` with the browser.
- [ ] `Get-FileHash .\Pulso-0.1.0-Windows-Setup.exe -Algorithm SHA256` matches the line in
      `SHA256SUMS.txt`.
- [ ] `Get-AuthenticodeSignature .\Pulso-0.1.0-Windows-Setup.exe | Format-List *` shows
      `Status : Valid` and a signer certificate issued to SignPath Foundation.

## 2. Install

- [ ] Open the file from Downloads. No SAC block, no SmartScreen "Windows protected your PC".
- [ ] The dialog "Install Pulso on this PC?" names the Android tools download, Google's terms
      (link "View terms" opens them in the browser), the start-with-Windows option and the phone
      screen setting. No administrator prompt.
- [ ] Press **Install**. The window opens on the setup checklist.
- [ ] `%LOCALAPPDATA%\Programs\Pulso\` holds only the program file;
      `Get-AuthenticodeSignature` on the **installed** copy is also `Valid`.
- [ ] Start Menu has **Pulso**; Settings > Apps > Installed apps lists **Pulso** with version
      0.1.0.

## 3. Tray and window

- [ ] The Pulso icon is next to the clock (or behind `^`); the tooltip says what Pulso is doing.
- [ ] Right-click menu: **Open Pulso**, **Show on phone**, **Preview on this PC**,
      **Start when I sign in** (ticked), **Quit Pulso**.
- [ ] Closing the window leaves the tray icon and shows the "Pulso is still running" note once.
- [ ] **Preview on this PC** opens `http://localhost:<port>` in the browser and the dashboard
      shows real values (CPU, RAM, disks, network, GPU with the RTX 4050 name and temperature).
- [ ] Starting Pulso again from the Start Menu only shows the existing window (one process in
      Task Manager).

## 4. Android tools (adb)

- [ ] Find out which Android tools Pulso uses: **Help > Open log folder**, open the newest log
      and look for the line `using adb at <path>` (written by phone_loop.rs). This PC already has
      adb (winget folder and `C:\platform-tools`), so Pulso may reuse one of them; write down the
      path.
- [ ] Optional, to exercise the download: if Pulso reused another copy, the download path was
      already tested in CI; only test it here if Pulso offered **Get started** / downloaded by
      itself. Then check that `%LOCALAPPDATA%\Pulso\` holds the platform-tools folder and that
      nothing was blocked by SAC (step 8).

## 5. Phone

Phone changes in this step (each with its undo):

- Enable Chrome on the phone: `adb shell pm enable com.android.chrome`.
  Undo: `adb shell pm disable-user com.android.chrome`.
- Pulso itself adds a USB forwarding and sets "Stay awake while charging over USB"; it undoes
  both on Quit (checked in step 6).

- [ ] Before plugging in, note the phone's stay-awake value:
      `adb shell settings get global stay_on_while_plugged_in` (expected `0`).
- [ ] Plug in the phone, unlock it, allow USB debugging if asked. The window goes from
      "Plug your phone into this PC with a USB cable." to "The dashboard is showing on your
      phone." (or explains what is missing).
- [ ] If Chrome is disabled, Pulso says it could not open the dashboard. Enable Chrome (command
      above), pass Chrome's first-run screens on the phone, update it in the Play Store, then
      press **Show on phone**.
- [ ] On the phone: the dashboard shows live values; tap once for full screen; the screen stays
      on while plugged in.
- [ ] Unplug the cable for 10 s and plug it back in: the open page recovers by itself (or Pulso
      opens it again after about 5 s).

## 6. Quit restores the phone

- [ ] Tray > **Quit Pulso**. The icon goes away within about 10 s.
- [ ] `adb reverse --list` no longer lists Pulso's port.
- [ ] `adb shell settings get global stay_on_while_plugged_in` is back to the value noted in step 5.
- [ ] Phone absent at quit: start Pulso, plug in, wait for the dashboard, unplug, then quit.
      The window said the setting will be put back next time. Plug the phone in, start Pulso,
      then quit with the phone plugged in: the value is back to the one noted in step 5 (the
      journal kept the original).

## 7. Uninstall

- [ ] Settings > Apps > Installed apps > Pulso > **Uninstall**. One confirmation names what goes
      (app, Android tools Pulso downloaded, settings and logs, start-up entry). With the phone
      plugged in, its setting is put back; with it unplugged, Pulso offers **Try again** /
      **Continue anyway**.
- [ ] Afterwards these are gone: `%LOCALAPPDATA%\Programs\Pulso\`, `%LOCALAPPDATA%\Pulso\`,
      `%APPDATA%\Pulso\`, the Start Menu shortcut, the "Installed apps" entry and the start-up
      entry (Task Manager > Startup apps).
- [ ] No `pulso*` file is left in `%TEMP%` after a minute (if one is, write down its name).

## 8. No Code Integrity blocks

- [ ] List Code Integrity events since the time noted in step 0:

  ```powershell
  $since = Get-Date '2026-12-31 20:00'   # the time you noted
  Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-CodeIntegrity/Operational'; StartTime = $since } |
    Where-Object { $_.Id -in 3033, 3034, 3076, 3077 } |
    Format-List TimeCreated, Id, Message
  ```

  Expected: **no 3077 event** (SAC block) and no 3033 event mentioning a Pulso path or adb. If
  the log cannot be read, open Event Viewer > Applications and Services Logs > Microsoft >
  Windows > CodeIntegrity > Operational instead.

## 9. Afterwards

- [ ] Re-install Pulso if you want to keep using it, and decide whether to keep Chrome enabled on
      the phone (undo command in step 5).
- [ ] Report the results; when all steps are OK, the older script version can be retired
      (planned for `1.0.0`).
