<p align="center">
  <img src="assets/icon-512.png" alt="Ferrisdesk" width="128">
</p>

<h1 align="center">Ferrisdesk</h1>

<p align="center">
  <b>Your Windows desktop, in Rust.</b><br>
  A folding corner, glass pens for your icons, a dynamic pill, a dock and widgets — in one small native app.
</p>

<p align="center">
  <a href="README.fr.md">Français</a> ·
  <a href="https://ganonduff.github.io/ferrisdesk/">Website</a>
</p>

<p align="center">
  <img src="docs/img/desktop.png" alt="A desktop with Ferrisdesk: clear-glass pens, the open flap, the island, two widgets and the dock">
  <br><sub>Drawn by Ferrisdesk's own rendering code, with made-up apps, files and wallpaper.</sub>
</p>

---

Ferrisdesk is a desktop toolkit for **Windows 10 / 11**, written in Rust with the raw Win32 API
(no UI framework, everything is drawn by hand into layered windows). It is **compatible
with most animated wallpapers**: the folded corner shows your live wallpaper on its back.

> **Status: early version (0.2).** It runs daily on the author's machines, but expect rough edges.
> Feedback and issues are welcome.

## What's inside

| Feature | What it does |
|---|---|
| **Flap** (*rabat*) | Fold back a corner of your desktop and keep files under it. The back of the flap shows your wallpaper **live**, animated ones included. Drag files onto the corner to stash them: each one stays where you put it. |
| **Pens** (*Enclos*) | Glass boxes on the desktop that group your icons. A *group* pen keeps its files in its own folder; a *folder* pen shows an existing folder (Downloads…). Roll them up with a double-click on the title, hide them (and the desktop icons) with a double-click on the empty desktop, sort with rules, draw a rectangle to create one (or a widget). Right-click an icon for the full Windows menu. Each pen has its own title font, size, style and alignment, and can hide its title bar. Frosted, clear glass, Mica or solid look. |
| **Island** (*Îlot*) | A pill, a notch or a bar at the top of the screen: notifications, clock, now playing, battery, timer. Click it for tabs: Clock (calendar and agenda), Player (media + volume), Apps, Notifications (the Windows ones: read, open, clear), Timer (countdown, Pomodoro, stopwatch), Shelf (files you drop on it), Clipboard history, Controls (Wi-Fi, Bluetooth, dark mode, brightness, screenshot, lock). Optional weather and system performance. It can replace the Windows volume bar and notification pop-ups, and hide when a window is maximized. |
| **Dock** | A macOS-style dock: pinned apps, Downloads and Recycle Bin, then running apps with a dot (in the order you opened them, like the taskbar), drag icons to reorder them, magnification, window previews on hover, badges (unread, attention), one dock per screen. Right-click an app for its recent items and the native window commands; the Recycle Bin shows its real empty/full icon and can be emptied, restored, or hidden from the desktop. It can hide itself always, or only when a window is maximized. It can **replace the Windows taskbar** — it then hosts the **notification area** itself (app tray icons, network, volume, clock). |
| **Widgets** | Analog or digital clock, calendar with the events of an `.ics` file or link, checklist memo, system performance. |
| **Updates of your apps** | An island tab lists the updates of your installed apps (through winget), to install one by one or all at once in a visible terminal, or to hide, and tells if Windows Update has something waiting. It only checks when you open the tab. |
| **Performance** | CPU, GPU, RAM, VRAM, temperatures (if the motherboard does not give the CPU's to Windows, it is read from LibreHardwareMonitor, Core Temp, HWiNFO or MSI Afterburner while one of them is open), download and upload speed, with small animated icons — in the dock, the island or a widget. You choose what to show. |
| **Settings** | One frosted-glass window with tabs, French and English. |
| **Updates** | Checks the GitHub releases at startup and every 6 hours (you can turn it off), and installs a new version with one click after checking its SHA-256. |

## Build

1. Install Rust from <https://rustup.rs> (default **MSVC** toolchain). If the Visual Studio *Build Tools*
   are missing, rustup offers them; you need the **Desktop development with C++** workload
   (it brings the linker and the Windows SDK that embeds the icon).
2. In this folder:

   ```powershell
   cargo build --release
   ```

3. Run `target\release\ferrisdesk.exe`. An icon appears in the notification area; its menu opens the settings.

Requirements: **Windows 10 version 2004 or later** (the window is excluded from screen capture),
**Windows 11 recommended** (on Windows 10 a yellow border can appear around the screen while the flap is open).

## Using it

| Action | Result |
|---|---|
| Hover the corner | The flap lifts a little |
| Drag the corner down / left | Opens or closes the stash; the flap follows the mouse |
| Drop files on the corner | They go into the stash |
| Double-click an item | Opens it |
| Drag an item out of the dark area | Puts it on the desktop, in a pen, a folder or an app, right where you drop it |
| First start | A welcome window asks what to turn on. `ferrisdesk.exe --accueil` opens it again |
| Ctrl + drag an app in the island | Moves it, in the Apps tab or around the clock |
| Tray icon | Left-click: open / close the flap. Right-click: stash folder, pens, island, dock, taskbar replacement, settings, quit |

Files are really moved to `%LOCALAPPDATA%\Ferrisdesk\Reserve`. If the app closes, nothing is lost.
Moves go through the Windows shell, so **Ctrl+Z in Explorer** undoes them and duplicates are renamed, never overwritten.
Pens live in `%LOCALAPPDATA%\Ferrisdesk\Enclos`. When Ferrisdesk closes **or crashes**, their files go back to the desktop
and the Windows taskbar comes back; on the next start they return to their pens. Pens linked to a folder are left alone.

If Ferrisdesk ever closes by itself, `%LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log` tells why
(panic, crash, or a normal exit).

## How it works (the short version)

- **Animated wallpapers.** The window is *not* attached to the wallpaper layer (WorkerW), where animated wallpapers draw.
  It is a transparent layered window kept just above the desktop, and **excluded from screen capture**
  (`SetWindowDisplayAffinity`). While the corner is hovered or open, the app captures the area with
  **Windows.Graphics.Capture** — it is invisible to the capture, so it gets what is *under* it: the live wallpaper.
- **Notification area.** Apps send their tray icons to the window named `Shell_TrayWnd`. Ferrisdesk creates one in front of
  Explorer's, reads every message, then forwards it unchanged — so Explorer keeps all its icons and nothing is lost if
  Ferrisdesk stops. This is the method replacement taskbars use.
- **Taskbar.** When the dock replaces it, the Windows taskbar is hidden (and put back exactly as it was when you untick the
  option or quit). If Ferrisdesk crashes or is killed,
  a small guardian (a second `ferrisdesk.exe`, without a window) does it.

```
src/main.rs      main window, mouse, drag & drop, menus, tray icon
src/capture.rs   live capture (Direct3D 11 + Windows.Graphics.Capture)
src/render.rs    software rendering: fold, icons, text (premultiplied BGRA)
src/stash.rs     stash folder, moves, icons, autostart, data folder
src/enclos.rs    pens: frosted-glass boxes of icons on the desktop
src/ilot.rs      the island
src/bulles.rs    Windows volume bar and pop-ups taken over by the island
src/notifs.rs    Windows notifications, read for the island
src/dessins.rs   drawn icons of the system shortcuts
src/dock.rs      the dock (and taskbar replacement)
src/gardien.rs   puts Windows back as it was on exit or after a crash
src/trayhost.rs  notification-area host
src/widgets.rs   clock, calendar, memo, performance
src/sysinfo.rs   system readings and weather; src/perf.rs draws them
src/capteurs.rs  CPU temperature read from a sensor program
src/glisser.rs   drag & drop target (the icon follows the mouse)
src/update.rs    updates from the GitHub releases
src/vitrine.rs   draws the picture above (test only)
src/reglages.rs  settings window
assets/          icon (make_icon.py draws it: pure Python, no dependency)
docs/            the GitHub Pages site
```

## Known limits

- The flap works on the primary monitor for now; docks and islands exist on every screen.
- Rendering is on the CPU: a few percent of one core while the flap is open (animated wallpaper).
- If the flap hides behind the desktop (depends on the Windows version and your wallpaper app), enable
  **Always on top of windows** in Settings → General.
- `Win+D` can hide the flap on some Windows versions: click the tray icon to bring it back.

## About the name

*Ferris* is the unofficial mascot of the Rust community; *desk* is the desktop. Ferrisdesk is an independent hobby
project, **not affiliated with the Rust Project or the Rust Foundation**. Ferrisdesk only
reads what Windows shows on screen.

## License

**Free for personal, non-commercial use. All other rights are reserved.** You can use the versions published here, read the
source and build it for yourself, but not sell or redistribute Ferrisdesk, or reuse its code, without permission.
The full terms are in [LICENSE](LICENSE).
