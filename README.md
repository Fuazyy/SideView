# Sideview

Sideview keeps a teammate’s Discord stream in a movable, click-through preview on one monitor. Either of you can draw on the stream and the other sees those marks scaled to their primary display. Discord handles video and voice. Sideview sends drawing events.

**Windows x64 · Rust · v0.5.0**

Download [Sideview-Windows-x64.zip](https://github.com/Fuazyy/SideView/releases/latest/download/Sideview-Windows-x64.zip) from [Releases](https://github.com/Fuazyy/SideView/releases), choose **Extract All**, then run **Sideview.exe**. The portable app needs no installer, virtual display driver or Rust toolchain. If you downloaded the source archive, see [Build from source](#build-from-source).

> [!IMPORTANT]
> **Keep Sideview closed during VALORANT.** [Riot’s VALORANT policy](https://developer.riotgames.com/docs/valorant) lists overlays that give immediate live directions such as “go here now” among unapproved uses. Live drawings can serve that purpose.
>
> For **Escape from Tarkov**, [BattlEye’s FAQ](https://www.battleye.com/support/faq/) says ordinary non-cheat overlays are generally supported unless the game developer decides otherwise. That guidance does not specifically approve Sideview or live drawing. Check the game’s rules before use. An anti-cheat system could still block or flag Sideview.

The portable build is unsigned. [Windows Smart App Control](https://support.microsoft.com/en-gb/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) can block it. Keep protection enabled if Windows blocks the app and request a trusted, signed release.

## Set up the preview

1. In Discord, open a screen share and select **Pop Out**. Turn off Discord’s **Stay On Top**. Leave the pop-out playing behind your other windows. Minimizing the source pauses the preview.
2. In Sideview, pick the pop-out under **Stream window** and click **Show overlay**. Use **Width** for the preview size and **Transparency** for visibility, from 0% solid to 100% invisible when locked.
3. Click **Edit overlay** or press **Ctrl + Shift + F7**. The blue outline means the preview accepts mouse input. Drag to move it, or select a corner to snap it into place.
4. Right-click the preview or click **Lock overlay** to pass clicks through. You can minimize the controls. Use a borderless or windowed app on your primary display. Exclusive fullscreen can cover desktop overlays.

| In Edit overlay | Effect |
| --- | --- |
| Scroll over the preview | Zoom around the pointer from 100% to 400%. The slider zooms around the center. |
| Shift + drag | Pan the cropped or zoomed picture. |
| Ctrl + drag, or **Crop** and drag | Keep the selected rectangle as the new 100% view. |
| **Reset view** | Restore the full picture without moving the preview. |

![Sideview preview controls](assets/editor.png)

## Try drawing on your own

Open **Live drawing → Solo test** while disconnected. This test works offline without Discord or a second PC.

1. Press **Ctrl + Shift + F4** and drag a small rectangle in a corner.
2. Press **Ctrl + Shift + F6** and draw in the rectangle. The full-screen copy shows what a friend would see. Toggle that copy with **Ctrl + Shift + F5**.
3. Try **Ctrl + Shift + F3** for **Monitor 1:1**. Solo test displays only the incoming copy at this size to avoid doubling the ink. Show incoming if the marks disappear.
4. Press **Esc** to leave draw mode. **Stop test** clears the test marks and restores your previous incoming visibility.

## Connect with a friend

Use **Sideview 0.5.0** on both PCs. One connection lets both people draw. Choose a saved friend for repeat sessions or an invite for a single session.

### Save a friend once

![Saved friends and password setup](assets/friends.png)

1. Both people open **Live drawing → Friends**. Each chooses a local name for the other person. The names can differ. Agree privately on the **same new, unique password** of 8–128 characters and enter it on both PCs. Avoid reusing an account password.
2. One person selects **Create code**, clicks **Copy code** when ready, privately sends the full `SVF-` setup code and stays connected. Share the password separately.
3. The other person copies just the code and selects **Join with code** in **Friends**. Wait for **Paired** on both PCs. Check that each PC saved the friend.

### Reconnect without a code

Both people open **Live drawing → Friends** and select each other in the saved list. Either person can click **Host**. Once the host is waiting, the other clicks **Join**. The host waits up to 10 minutes. Sideview starts disconnected each time you open it.

Each Windows user can save up to 12 friends. **Forget** removes the local entry. To change a password, remove the entry on both PCs and pair again. Setup requires internet access. Reconnecting uses the same internet relay. If that relay changes or either person loses the saved profile, pair again.

### One-time invite

In **Live drawing**, click **Internet invite**, wait for **Internet**, then click **Copy invite**. Send the entire `SV2-` code privately as its own message and stay connected. The other person copies it and clicks **Join from clipboard**. For reachable devices on the same local network, the host can use **LAN** instead. LAN invites include private IPv4 addresses. These invitations do not save a friend.

Invites are single-use and expire after 10 minutes. Anyone with an ordinary invite can use it while valid. Codes may remain in clipboard history or chat. Keep setup codes, invites, passwords and saved profiles out of public posts, screenshots and bug reports.

## Draw together

Only the person sending marks needs a zone. For accurate placement, the stream should show the entire picture filling the recipient’s primary display. In Discord, share the game or app window to help avoid sending overlays back into the stream. Video delay can still affect timing.

| Zone | When to use it |
| --- | --- |
| **Select zone** | Drag over the whole video frame. Exclude black bars, controls and other streams. Reselect after moving the video. |
| **Use preview** | Follow the Sideview preview as it moves or resizes. Crop away borders and leave zoom at 100% so the whole frame is visible. |
| **Monitor 1:1** | Use the entire primary monitor when the video fills it. |

Press **Ctrl + Shift + F6** and drag inside the blue frame. **The drawing zone skips the Sideview panel wherever you move it.** Drag its title bar, pick a color or adjust a brush while drawing. Minimize the panel to reach the area underneath.

- **Pen** and **Highlight** draw freehand. **Line**, **Arrow**, **Box** and **Oval** follow a drag. Choose a color, size, opacity and round or square tip. **Eraser** removes your own marks.
- **Auto-fade** ranges from Off to 30 seconds. At two seconds, the beginning of a long pen stroke fades while you’re still drawing. Shapes fade together. Changes apply to new strokes.
- **Ctrl + Z**, **Ctrl + Y** and **Ctrl + Delete** undo, redo and clear your marks on both screens when the drawing surface or panel has focus.
- **Esc**, right-click inside the zone or use the draw shortcut again to stop. **Hide incoming** toggles the other person’s marks on your PC. **Disconnect** ends the session and clears the canvas.

![Live drawing controls](assets/drawing.png)

## Default shortcuts

Hold **Ctrl + Shift** with the key below. Open **Keybinds**, click an action, press a new combination and select **Save changes**. Use **×** to unbind a shortcut, **Esc** to cancel recording, or **Restore defaults** to reset the list before saving.

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| F3 | Use the whole primary monitor | F7 | Edit or lock the preview |
| F4 | Select a new drawing zone | F8 | Show or hide the preview |
| F5 | Hide or show incoming marks | F9 | Cycle corners |
| F6 | Start or stop drawing | F10 | Cycle widths |

Changing zones while drawing keeps draw mode active. **Esc** during selection keeps the previous zone. Windows registers shortcuts globally while Sideview runs, even when minimized. Choose combinations that do not conflict with other apps. Turn off drawing and lock the preview before returning to the game. Drawing, selection and editing can take focus and consume mouse input.

## How it works and what it saves

- **Preview.** [Windows Desktop Window Manager thumbnails](https://learn.microsoft.com/en-us/windows/win32/dwm/thumbnail-ovw) display the selected window. Sideview watches its size, visibility and lifetime with out-of-context Windows event hooks. It uses `RegisterHotKey` for shortcuts and its own layered windows for ink. It does not inject into games, read game memory or automate gameplay.
- **Drawing.** Encrypted iroh QUIC connections carry normalized points, brush settings, timing and drawing commands. A peer cannot control your input through Sideview. Ink updates when marks change or fade. History and network queues have limits.
- **Network.** Internet connections use [n0’s public iroh relays](https://docs.iroh.computer/add-a-relay), intended for development and testing. Availability varies. A relay sees connection metadata and a direct connection may reveal each peer’s IP address. If a relay is unreachable, check connectivity on both PCs. If the host is unreachable, verify they’re waiting or swap roles.
- **Preferences.** `%LOCALAPPDATA%\Sideview` contains `settings.txt`, `drawing.txt` and `keybinds.txt` for preview, drawing and shortcut preferences. Sideview does not save strokes or invite codes there.
- **Friends.** `friends.dat` holds local names, passwords, pairing keys and relay addresses encrypted with [Windows DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) for the current Windows user. Other software running as that user may be able to decrypt the file. Saved sessions check both peer identities and the shared password using connection-specific proofs. The password itself stays local. Never include this file in a release or commit.

## Build from source

Use stable 64-bit Rust on Windows with the MSVC build tools and Windows SDK. For the Windows GNU target, put LLVM-MinGW on `PATH`, set `CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-clang` and `AR_x86_64_pc_windows_gnu=llvm-ar`, and keep the LLD settings in `.cargo/config.toml`.

```powershell
cargo build --release --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The executable is `target\release\sideview.exe`. On an unlocked desktop, run `cargo test --release --locked -- --include-ignored --test-threads=1` to exercise native windows and shortcut registration. Set `SIDEVIEW_PAIR_TEST=1` to include public relay tests or `SIDEVIEW_UI_IMAGES=1` to save screenshots to `target`. The optional `tests\smoke.ps1` checks preview behavior and resource use.

### Packaging and signing

For a Windows GNU release, run `cargo fetch --locked` and then `.\tools\dependency-notices.ps1` in PowerShell 7. Include the generated dependency notices and [START HERE.txt](START%20HERE.txt) alongside `Sideview.exe` in the ZIP. Share the release archive only. Leave local settings and friend profiles out of the package.

To check an unsigned bundle, put `Sideview-Windows-x64.zip` and the matching `Sideview.exe` in the project root. To sign a separate copy, use a [publicly trusted code-signing certificate](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control) in the current user’s Personal store and the Windows SDK’s SignTool. Replace the placeholders with your provider’s details.

```powershell
.\tools\sign-release.ps1 -CheckOnly
.\tools\sign-release.ps1 -CertificateThumbprint '<40 hex digits>' -TimestampUrl '<provider timestamp URL>'
```

The signing script checks the signer, timestamp and Windows trust before writing a new signed ZIP under `target`.
