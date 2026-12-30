<p align="center">
  <img src="assets/icon-512.png" alt="Ferrisdesk" width="128">
</p>

<h1 align="center">Ferrisdesk</h1>

<p align="center">
  <b>Organize and customize your Windows desktop.</b><br>
  Icon groups, a dock, an island at the top of the screen, an app view, tiling, widgets, and a folding corner for your files.
</p>

<p align="center">
  <a href="https://github.com/Ganonduff/ferrisdesk/releases/latest"><b>Download</b></a> ·
  <a href="https://ganonduff.github.io/ferrisdesk/">Website</a> ·
  <a href="https://buymeacoffee.com/ferrisdesk">☕ Buy me a coffee</a> ·
  <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <a href="https://ganonduff.github.io/ferrisdesk/#video"><img src="docs/img/demo-en.webp" width="800" alt="Ferrisdesk in action: the island, the flap, the app view and tiling"></a>
  <br><b><a href="https://ganonduff.github.io/ferrisdesk/#video">▶ Watch the video (36 s)</a></b>
  <br><sub>Ferrisdesk's own drawing code, on a made-up desktop. The app windows are invented.</sub>
</p>

Ferrisdesk is an app for Windows 10 and 11, written in Rust. You turn on only the parts you want, and Windows
goes back to how it was when you quit. It works with most animated wallpapers.

This is an early version (0.2) made by one person. If something breaks, please
[open an issue](https://github.com/Ganonduff/ferrisdesk/issues).

## Install

1. Download `ferrisdesk.exe` from the [latest release](https://github.com/Ganonduff/ferrisdesk/releases/latest) and put it in a folder you will keep.
2. Run it. There is no installer. Windows SmartScreen may warn you because the file is not code-signed: *More info* → *Run anyway*.
3. Choose what to turn on in the welcome window.

You need Windows 10 version 2004 or later, 64-bit. Windows 11 is better: on Windows 10, some glass effects are
missing, and a yellow border can appear around the screen while the flap is open.

**To remove it:** in Settings → General, turn off *Start with Windows* and *Desktop right-click menu*. Right-click
the open flap and choose *Put everything back on the desktop*. Then quit from the tray icon and delete
`ferrisdesk.exe` and the `%LOCALAPPDATA%\Ferrisdesk` folder.

## What it does

### Pens (icon groups)

- A pen is a box on the desktop that holds icons. A *group* pen has its own files; a *folder* pen shows an existing folder.
- Draw a rectangle on the empty desktop to create one.
- New desktop files can be sorted into pens by type.
- Double-click a title to roll the pen up. Double-click the empty desktop to hide all pens.
- Each pen can have its own color and title style.
- A pen can have tabs, each with its own files or folder: click the + in its title bar. Drag a file over a tab to open it.

### Dock

- Shows the apps you keep and the open ones, on each screen, with window previews and unread badges.
- Sits at the bottom, top, left or right of the screen.
- Keeps folders too. A click shows what is inside, next to the dock. Drop a file on a folder to move it there.
- Drop a file on an app to open it with that app. Hold it there to bring the app's window forward and drop the file inside.
- On the first launch, it takes over the apps pinned to your taskbar, in the same order.
- Can replace the Windows taskbar. It then shows the notification area, the keyboard language and the clock, and the Start menu can open on the side of its icon.
- Can hide all the time, or only when a window is maximized.
- Pick its color, glass effect (frosted, clear, Mica), opacity and transparency, as for the island, the pens and the widgets.

### App view

<img src="docs/img/apps-en.webp" width="700" alt="The app view">

- The dock's Start button shows all your apps in a large panel, with a search. It also finds your files, folders and programs missing from the menu, network drives included. Small typos are fine, a sum such as `125*1.2` shows its result, and `Ctrl + Enter` searches the web in your browser. An option brings back the Windows Start menu.
- Pin your favorite apps at the top, or on the island (right-click → *Pin to the island*).
- Drag an app onto another to put them in a group, and give it a name.
- Also holds File Explorer, the settings and the power menu (sleep, restart, shut down…).
- Pick its color, glass effect, opacity and icon size. The Windows key can open it too.

### Tiling

<img src="docs/img/tiling-en.webp" width="700" alt="Four tiled windows">

- An optional mode: open windows share the screen without overlapping. A new window takes half of the active one's space, and the others slide to make room.
- Drag a window by its title to put it elsewhere, or drag an edge to change how the space is shared. Everything works from the keyboard too.
- With several screens, an app opens on the one with the mouse (optional).
- Choose which screens and which Windows desktops use it. Elsewhere, windows are left alone.
- Pick the speed, the bounce, the gap between windows and the apps to leave alone. When you turn the mode off, windows go back where they were.

### Island

- A small bar at the top of the screen with the time, notifications, the current song and, if you want, the weather.
- Click it for a summary: the weather, your next event, the song that plays, the latest notification and the last thing you copied. Click a line to see more.
- Tabs for the calendar, media controls and volume for each app, timer and Pomodoro, clipboard history, a shelf for files, and quick settings (Wi-Fi, Bluetooth, brightness…).
- Clipboard history (texts, pictures, files): search it, pin what you use often, and paste with a click or Enter. A new screenshot waits below the island, ready to be dragged into a chat or a folder.
- Shows a sign when an app is using your microphone or camera. Point at it for the app's name.
- Can replace the Windows volume bar and notification pop-ups.
- Lists the updates of your installed apps (through winget) and installs the ones you choose in a visible terminal.

### Virtual desktops

- The island shows the number of the desktop you are on. Click it to see them all, with their windows live: go to one, add one or close one.
- If you want, up to four desktops show live on the wallpaper, on the left or right, slightly tilted, on the screen you choose or on all of them. Click one to go there.

### Widgets

- Clock, calendar (with events from an `.ics` file or link), checklist, and PC performance.

### Flap

- Fold back a corner of the desktop to keep files under it. Drop files on the corner to put them there.
- The back of the flap shows your wallpaper live, even an animated one.
- It can stay on top of your windows, and hide during full-screen games and videos.

### Keyboard shortcuts

They work from any app, and you can change or remove each one in Settings → Shortcuts.

| Keys | What it does |
|---|---|
| `Win + Alt + E` | Brings the pens and widgets in front of your windows. Click beside them or press Esc to put them back. |
| `Win + Alt + X` | Hides or shows the pens. |
| `Win + Alt + C` | Opens or closes the flap, in front of your windows. |
| `Win + Alt + I` | Opens the island. |
| `Win + Alt + A` | Opens the notifications in the island. |
| `Win + Alt + V` | Opens the clipboard history in the island: type to search, Enter to paste. |
| `Win + Alt + S` | Opens the app view. |
| `Win + Alt + O` | Opens the settings. |
| `Win + Alt + Space` | Turns tiling on or off. |

While tiling is on:

| Keys | What it does |
|---|---|
| `Ctrl + Win + Alt + arrows` | Goes to the next window that way. |
| `Win + Alt + Shift + arrows` | Moves the window. |
| `Win + Alt + Enter` | Gives the window all the space, or puts it back. |
| `Win + Alt + Shift + R` | Puts two windows side by side, or stacked. |
| `Win + Alt + Shift + F` | Takes the window out of the tiling, or puts it back. |

### PC performance

- CPU, GPU, memory, temperatures and network speed as ring gauges, in the dock, the island or a widget.
- If Windows cannot read the CPU temperature, Ferrisdesk takes it from LibreHardwareMonitor, Core Temp, HWiNFO or MSI Afterburner while one of them is open.

### Backup

Settings → General saves your settings, pens, widgets and dock to a single file. Restore it after a reinstall or on another PC; on a new PC, the welcome window offers it too.

- Your files are not in it. Copy them separately, including those in the pens and under the flap.
- After a restore, files on the desktop go back to the pen they were in, if they have the same name.
- The state before the restore is kept, so you can go back.
- The file also holds your city, your calendar link and the text of your memos: keep it to yourself.

The whole app is in English and French.

## Your files

- Files in a group pen are moved to `%LOCALAPPDATA%\Ferrisdesk\Enclos`. When Ferrisdesk quits or crashes, they go back to the desktop, and return to their pens at the next start.
- Files under the flap are in `%LOCALAPPDATA%\Ferrisdesk\Reserve`. They stay there when Ferrisdesk is closed.
- Folder pens never move anything.
- Ctrl+Z in File Explorer undoes a move. A file with the same name is renamed, never overwritten.

If Ferrisdesk closes by itself, `%LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log` says why.

**Clipboard history:** kept in memory only, except the items you pin, which are encrypted for your Windows account in `%LOCALAPPDATA%\Ferrisdesk\Copies`. An option keeps the rest there too. Copies that password managers mark as private are ignored. A picture you drag out or open becomes an ordinary file in its `Images` folder, deleted at a later start once it is a day old.

## What goes online

- **Ferrisdesk updates:** asks GitHub at startup, then every 6 hours. You can turn this off. Nothing is installed without your click, and the file's SHA-256 is checked first.
- **Weather**, if you turn it on: your city's location is sent to open-meteo.com.
- **Calendar**, if you add a link: Ferrisdesk downloads it directly.
- **App updates**, if you use them: winget and Windows Update do the search.

There is no account and no tracking.

## Good to know

- The flap works on the main screen only. The dock and the island work on every screen.
- The Start menu opens where Windows puts it, even with the dock at the top or on a side.
- Drawing is done by the processor: expect a few percent of one core while the flap is open over an animated wallpaper.
- If the flap disappears behind the desktop, turn on *Always on top of windows* in Settings → Flap.
- `Win+D` can hide the flap on some versions of Windows. Right-click the tray icon and choose *Open the flap* to bring it back.
- `ferrisdesk.exe --accueil` opens the welcome window again.

## Build it yourself

You need [Rust](https://rustup.rs) (MSVC toolchain) and the *Desktop development with C++* workload of the Visual Studio Build Tools.

```powershell
git clone https://github.com/Ganonduff/ferrisdesk
cd ferrisdesk
cargo build --release
```

The program is `target\release\ferrisdesk.exe`.

<details>
<summary>How the code works</summary>

Ferrisdesk uses the Win32 API directly, without a UI framework. Comments and names in the code are in French.

- **Live wallpaper on the flap.** The flap is a transparent window above the desktop, excluded from screen capture (`SetWindowDisplayAffinity`). While it is open, the app captures that area with Windows.Graphics.Capture, so it gets what is under the flap.
- **Notification area.** Apps send their tray icons to the window named `Shell_TrayWnd`. Ferrisdesk creates one in front of Explorer's, reads each message, then passes it on, so Explorer keeps its icons.
- **After a crash.** A second `ferrisdesk.exe` without a window waits in the background. If the first one stops, it brings back the taskbar and the files.

| File | Role |
|---|---|
| `main.rs`, `capture.rs`, `stash.rs` | flap, live capture, stashed files |
| `enclos.rs`, `enclos/onglets.rs`, `titre.rs`, `devant.rs` | pens |
| `dock.rs`, `clavier.rs`, `trayhost.rs`, `panneau.rs`, `pile.rs`, `ouvrir_avec.rs` | dock, notification area, its panels and folders |
| `lanceur.rs`, `calcul.rs`, `applis.rs`, `recherche.rs`, `demarrer.rs`, `demarrer_epingler.rs` | app view, Windows Start menu |
| `ilot.rs`, `notifs.rs`, `action_notif.rs`, `bulles.rs`, `copies.rs`, `temoin.rs` | island, notifications, volume, microphone and camera sign, clipboard history |
| `widgets.rs`, `agenda.rs` | widgets, calendar |
| `traits.rs` | the island's icons |
| `sysinfo.rs`, `capteurs.rs`, `perf.rs` | PC readings and weather |
| `logiciels.rs`, `update.rs` | app updates, Ferrisdesk updates |
| `reglages.rs`, `config.rs`, `raccourcis.rs`, `sauvegarde.rs` | settings, keyboard shortcuts, backup |
| `gardien.rs` | puts Windows back as it was |
| `render.rs` | drawing: shapes, images, text |

</details>

## Support

Ferrisdesk is made by one person. If you like it, you can [buy me a coffee ☕](https://buymeacoffee.com/ferrisdesk). Thank you!

## License

Free for personal, non-commercial use. You can read the source and build it for yourself, but not sell or redistribute
Ferrisdesk, or reuse its code, without permission. All other rights are reserved: see [LICENSE](LICENSE).

*Ferris* is the unofficial mascot of the Rust community. Ferrisdesk is a personal project, not affiliated with the Rust
Project or the Rust Foundation.
