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

---

Ferrisdesk is a desktop toolkit for **Windows 10 / 11**, written in Rust with the raw Win32 API
(no UI framework, everything is drawn by hand into layered windows). It is **compatible with
Wallpaper Engine**: the folded corner shows your live wallpaper on its back.

> **Status: early version (0.1).** It runs daily on the author's machines, but expect rough edges.
> Feedback and issues are welcome.

## What's inside

| Feature | What it does |
|---|---|
| **Flap** (*rabat*) | Fold back a corner of your desktop and keep files under it. The back of the flap shows your wallpaper **live**, Wallpaper Engine included. Drag files onto the corner to stash them. |
| **Pens** (*Enclos*) | Frosted-glass boxes on the desktop that group your icons. A *group* pen keeps its files in its own folder; a *folder* pen shows an existing folder (Downloads…). Roll them up with a double-click on the title, hide them (and the desktop icons) with a double-click on the empty desktop, sort with rules, draw a rectangle to create one. Acrylic, Mica or solid look. |
| **Island** (*Îlot*) | A pill, a notch or a bar at the top of the screen: clock, now playing, battery, timer. Click it for tabs: Home (media + volume), Timer (countdown, Pomodoro, stopwatch), Shelf (files you drop on it), Clipboard history, Controls (Wi-Fi, Bluetooth, dark mode, brightness, screenshot, lock). Optional weather and CPU/memory. |
| **Dock** | A macOS-style dock: pinned apps, running apps with a dot, magnification, window previews on hover, badges (Recycle Bin, unread, attention), one dock per screen. It can **replace the Windows taskbar** — it then hosts the **notification area** itself (app tray icons, network, volume, clock). |
| **Widgets** | Analog or digital clock, calendar with the events of an `.ics` file or link, checklist memo. |
| **Settings** | One frosted-glass window with tabs, French and English. |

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
| Drag an item out of the dark area | Puts it back on the desktop |
| Tray icon | Left-click: open / close the flap. Right-click: stash folder, pens, island, dock, taskbar replacement, settings, quit |

Files are really moved to `%LOCALAPPDATA%\Ferrisdesk\Reserve`. If the app closes, nothing is lost.
Moves go through the Windows shell, so **Ctrl+Z in Explorer** undoes them and duplicates are renamed, never overwritten.
Pens live in `%LOCALAPPDATA%\Ferrisdesk\Enclos`.

If Ferrisdesk ever closes by itself, `%LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log` tells why
(panic, crash, or a normal exit).

## How it works (the short version)

- **Wallpaper Engine.** The window is *not* attached to the wallpaper layer (WorkerW) where Wallpaper Engine draws.
  It is a transparent layered window kept just above the desktop, and **excluded from screen capture**
  (`SetWindowDisplayAffinity`). While the corner is hovered or open, the app captures the area with
  **Windows.Graphics.Capture** — it is invisible to the capture, so it gets what is *under* it: the live wallpaper.
- **Notification area.** Apps send their tray icons to the window named `Shell_TrayWnd`. Ferrisdesk creates one in front of
  Explorer's, reads every message, then forwards it unchanged — so Explorer keeps all its icons and nothing is lost if
  Ferrisdesk stops. This is the method replacement taskbars use.
- **Taskbar.** When the dock replaces it, the Windows taskbar is hidden (and put back exactly as it was when you untick the
  option or quit). If Ferrisdesk is killed instead of quit, just start it again.

```
src/main.rs      main window, mouse, drag & drop, menus, tray icon
src/capture.rs   live capture (Direct3D 11 + Windows.Graphics.Capture)
src/render.rs    software rendering: fold, icons, text (premultiplied BGRA)
src/stash.rs     stash folder, moves, icons, autostart, data folder
src/enclos.rs    pens: frosted-glass boxes of icons on the desktop
src/ilot.rs      the island
src/dock.rs      the dock (and taskbar replacement)
src/trayhost.rs  notification-area host
src/widgets.rs   clock, calendar, memo
src/reglages.rs  settings window
assets/          icon (make_icon.py draws it: pure Python, no dependency)
docs/            the GitHub Pages site
```

## Known limits

- The flap works on the primary monitor for now; docks and islands exist on every screen.
- Rendering is on the CPU: a few percent of one core while the flap is open (animated wallpaper).
- If the flap hides behind the desktop (depends on the Windows version and Wallpaper Engine setup), enable
  **Always on top of windows** in Settings → General.
- `Win+D` can hide the flap on some Windows versions: click the tray icon to bring it back.

## About the name

*Ferris* is the unofficial mascot of the Rust community; *desk* is the desktop. Ferrisdesk is an independent hobby
project, **not affiliated with the Rust Project or the Rust Foundation**. Wallpaper Engine belongs to its respective
owners; Ferrisdesk only reads what Windows shows on screen.

## License

There is no license yet: the source is published so you can read it and follow the project, but **all rights are reserved**.
Please don't reuse or redistribute the code for now. A license may be added later.
