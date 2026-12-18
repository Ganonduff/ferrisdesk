//! L'îlot : une pilule (ou une encoche, ou une barre) en haut de l'écran,
//! qui montre l'heure, le morceau en cours, la batterie, un minuteur, l'étagère...
//! Au clic, il s'ouvre en un panneau à onglets :
//! - Accueil : morceau en cours (pochette, lecture/pause) ou grande heure, et volume ;
//! - Minuteur : compte à rebours, Pomodoro, chronomètre ;
//! - Étagère : fichiers déposés sur l'îlot, à rouvrir ou à glisser ailleurs ;
//! - Presse-papiers : les derniers textes copiés ;
//! - Contrôles : Wi-Fi, Bluetooth, mode sombre, luminosité, capture, verrouillage.
//!
//! Comme le rabat, c'est une fenêtre transparente dessinée à la main
//! (UpdateLayeredWindow) : les pixels transparents laissent passer les clics.
//! Les changements de taille suivent un ressort, pour un mouvement souple.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, IlotCouleur, IlotPosition, IlotStyle};
use crate::extras::{self, Controls, Mode, Timer, TimerEvent};
use crate::i18n::{langue, tr};
use crate::media::{self, Cmd, Media};
use crate::render::{Canvas, Text};
use crate::{ecrans, reglages, stash, trayhost, Surface};

/// Le morceau en cours a changé (envoyé par le fil de media.rs).
pub const WM_ISLAND_MEDIA: u32 = WM_APP + 9;
/// L'état du Wi-Fi / Bluetooth / luminosité a été relu.
const WM_ISLAND_CTRL: u32 = WM_APP + 10;
const WM_ISLAND_CLOSE: u32 = WM_APP + 20;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const ANIM_TIMER: usize = 1;
const CLOCK_TIMER: usize = 2;
const SHELF_MAX: usize = 30;

type R4 = (f32, f32, f32, f32);

// Icônes (police Segoe Fluent Icons / MDL2 Assets de Windows).
const IC_HOME: char = '\u{E8D6}';
const IC_TIMER: char = '\u{E916}';
const IC_SHELF: char = '\u{E8B7}';
const IC_CLIP: char = '\u{E77F}';
const IC_CTRL: char = '\u{E713}';
const IC_PLAY: char = '\u{E768}';
const IC_PAUSE: char = '\u{E769}';
const IC_PREV: char = '\u{E892}';
const IC_NEXT: char = '\u{E893}';
const IC_STOP: char = '\u{E71A}';
const IC_ADD: char = '\u{E710}';
const IC_RESTART: char = '\u{E72C}';
const IC_VOL: char = '\u{E767}';
const IC_MUTE: char = '\u{E74F}';
const IC_WIFI: char = '\u{E701}';
const IC_BT: char = '\u{E702}';
const IC_MOON: char = '\u{E708}';
const IC_SHOT: char = '\u{E722}';
const IC_LOCK: char = '\u{E72E}';
const IC_SUN: char = '\u{E706}';
const IC_COPY: char = '\u{E8C8}';
const IC_APPS: char = '\u{E71D}';
const IC_CLOUD: char = '\u{E753}';
const IC_SYS: char = '\u{E9D9}';
const IC_NOTIF: char = '\u{EA8F}';

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Tab(u8),
    Prev,
    Play,
    Next,
    Mute,
    Start(u32),
    Pomodoro,
    Chrono,
    Pause,
    Stop,
    AddMin,
    Restart,
    ShelfItem(usize),
    ShelfClear,
    Clip(usize),
    ClipClear,
    Wifi,
    Bt,
    Dark,
    Shot,
    Lock,
    Settings,
    App(usize),
    AppAdd,
    /// Appli épinglée dans la pilule repliée (index dans `pill_apps`).
    PillApp(usize),
    /// Icône de notification d'une appli, et le centre de notifications de Windows.
    Notif(usize),
    Centre,
}

/// Valeur animée par un ressort (léger rebond à l'arrivée).
#[derive(Clone, Copy, Default)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn step(&mut self, target: f32) -> bool {
        self.v = (self.v + (target - self.x) * 0.16) * 0.70;
        self.x += self.v;
        let moving = (target - self.x).abs() > 0.3 || self.v.abs() > 0.3;
        if !moving {
            self.x = target;
            self.v = 0.0;
        }
        moving
    }
}

struct Island {
    hwnd: HWND,
    /// L'écran de cet îlot (voir ecrans.rs).
    ecran: String,
    /// L'îlot principal : lui seul fait avancer le minuteur et suit le presse-papiers.
    chef: bool,
    /// Échelle : mise à l'échelle de l'écran × taille choisie.
    k: f32,
    mon: RECT,
    win: (i32, i32, i32, i32),
    canvas: Canvas,
    surface: Surface,
    text: Text,
    bold: Text,
    icons: Text,
    w: Spring,
    h: Spring,
    /// 0 = replié, 100 = déplié (fondu du contenu).
    open: Spring,
    hover_t: f32,
    expanded: bool,
    hover: bool,
    line: bool,
    /// Moment où la souris est partie (peut être dans le futur pour garder ouvert).
    left_at: Option<Instant>,
    vol_flash: Option<Instant>,
    clip_flash: Option<Instant>,
    vol: (f32, bool),
    media: Media,
    hidden: bool,
    clock: String,
    page: u8,
    timer: Option<Timer>,
    timer_done: Option<Instant>,
    shelf: Vec<PathBuf>,
    shelf_items: Vec<stash::Item>,
    controls: Controls,
    clip_listening: bool,
    buttons: Vec<(R4, Act)>,
    hover_act: Option<Act>,
    press: Option<(Act, f32, f32)>,
    vol_track: Option<R4>,
    bright_track: Option<R4>,
    drag_vol: bool,
    drag_bright: bool,
    timer_on: bool,
    /// Dernière appli au premier plan (nom du .exe), pour le mode discret.
    last_app: String,
    /// Icônes des applis épinglées (par chemin).
    app_icons: std::collections::HashMap<String, stash::Item>,
    /// Applis montrées dans la pilule (à gauche puis à droite de l'heure).
    pill_apps: Vec<String>,
}

thread_local! {
    /// Un îlot par écran, le principal en premier.
    static IL: RefCell<Vec<Island>> = const { RefCell::new(Vec::new()) };
    /// L'îlot dont on traite un message en ce moment.
    static COURANT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

/// Désigne l'îlot visé par `with`, le temps de vivre de cette valeur.
struct Pour(isize);

fn pour(h: HWND) -> Pour {
    Pour(COURANT.with(|c| c.replace(h.0 as isize)))
}

impl Drop for Pour {
    fn drop(&mut self) {
        COURANT.with(|c| c.set(self.0));
    }
}

fn ilots() -> Vec<HWND> {
    IL.with(|s| s.try_borrow().map(|g| g.iter().map(|i| i.hwnd).collect()).unwrap_or_default())
}

/// Applique `f` à chaque îlot.
fn chacun(mut f: impl FnMut(&mut Island)) {
    for h in ilots() {
        let _p = pour(h);
        with(&mut f);
    }
}

/// Le minuteur et l'étagère sont les mêmes sur tous les écrans : l'îlot qui
/// vient de changer donne son état aux autres.
fn partager() {
    let Some((moi, timer, done, shelf)) = with(|i| (i.hwnd, i.timer.clone(), i.timer_done, i.shelf.clone())) else { return };
    chacun(|i| {
        if i.hwnd != moi {
            i.timer = timer.clone();
            i.timer_done = done;
            if i.shelf != shelf {
                i.shelf = shelf.clone();
                i.shelf_items = shelf.iter().map(|p| stash::load_item(p.clone())).collect();
            }
            i.start_anim();
        }
    });
}

/// Les icônes de notification ont changé (onglet Notifications).
pub fn icones_changees() {
    chacun(|i| {
        if i.expanded && i.page == 8 {
            i.start_anim();
        }
    });
}

fn with<R>(f: impl FnOnce(&mut Island) -> R) -> Option<R> {
    let h = COURANT.with(|c| c.get());
    IL.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.iter_mut().find(|i| i.hwnd.0 as isize == h).map(f)))
}

// ---------------------------------------------------------------------------
// Démarrage

/// Crée ou retire les îlots selon les réglages et les écrans branchés.
pub fn config_changed() {
    let cfg = config::get();
    let voulus = if cfg.ilot { ecrans::choisis(cfg.ilot_tous_ecrans) } else { Vec::new() };
    let presents: Vec<(HWND, String)> = IL.with(|s| s.borrow().iter().map(|i| (i.hwnd, i.ecran.clone())).collect());
    for (h, cle) in &presents {
        if !voulus.iter().any(|e| e.cle == *cle) {
            destroy(*h);
        }
    }
    for e in &voulus {
        if !presents.iter().any(|p| p.1 == e.cle) {
            create(&e.cle);
        }
    }
    // L'écran principal en premier : c'est lui qui mène (minuteur, presse-papiers).
    IL.with(|s| s.borrow_mut().sort_by_key(|i| voulus.iter().position(|e| e.cle == i.ecran)));
    let chef = ilots().first().copied();
    if let Some(h) = chef {
        media::start(h, WM_ISLAND_MEDIA);
        crate::sysinfo::start_perf();
        crate::sysinfo::start_meteo();
    }
    chacun(|i| {
        i.chef = Some(i.hwnd) == chef;
        i.update_clip_listener();
        i.relayout();
        i.start_anim();
    });
}

pub fn shutdown() {
    for h in ilots() {
        destroy(h);
    }
}

fn destroy(h: HWND) {
    let retire = IL.with(|s| {
        let mut s = s.borrow_mut();
        s.iter().position(|i| i.hwnd == h).map(|n| s.remove(n))
    });
    if let Some(i) = retire {
        unsafe {
            if i.clip_listening {
                let _ = RemoveClipboardFormatListener(h);
            }
            let _ = DestroyWindow(h);
        }
    }
}

fn create(ecran: &str) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_HAND).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskIlot"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskIlot"), w!("Ferrisdesk"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        let shelf = extras::shelf_load();
        let shelf_items = shelf.iter().map(|p| stash::load_item(p.clone())).collect();
        // Un minuteur peut déjà tourner sur un autre écran.
        let (timer, timer_done) = IL.with(|s| s.borrow().first().map(|i| (i.timer.clone(), i.timer_done))).unwrap_or_default();
        let isl = Island {
            hwnd,
            ecran: ecran.to_string(),
            chef: false,
            k: 1.0,
            mon: RECT::default(),
            win: (0, 0, 1, 1),
            canvas: Canvas::new(1, 1),
            surface: Surface::new(1, 1),
            text: Text::new(),
            bold: Text::with_fonts(&["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf"]),
            icons: Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]),
            w: Spring::default(),
            h: Spring::default(),
            open: Spring::default(),
            hover_t: 0.0,
            expanded: false,
            hover: false,
            line: false,
            left_at: Some(Instant::now()),
            vol_flash: None,
            clip_flash: None,
            vol: media::volume().unwrap_or((0.5, false)),
            media: media::current(),
            hidden: false,
            clock: String::new(),
            page: 0,
            timer,
            timer_done,
            shelf,
            shelf_items,
            controls: Controls::default(),
            clip_listening: false,
            buttons: Vec::new(),
            hover_act: None,
            press: None,
            vol_track: None,
            bright_track: None,
            drag_vol: false,
            drag_bright: false,
            timer_on: false,
            last_app: String::new(),
            app_icons: std::collections::HashMap::new(),
            pill_apps: Vec::new(),
        };
        IL.with(|s| s.borrow_mut().push(isl));
        let _p = pour(hwnd);
        with(|i| {
            i.clock = clock_text(config::get().ilot_secondes);
            i.relayout();
            let (tw, th) = i.target();
            i.w.x = tw;
            i.h.x = th;
            i.draw();
        });
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, CLOCK_TIMER, 1000, None);
    }
}

// ---------------------------------------------------------------------------
// Heure

fn clock_text(secs: bool) -> String {
    let t = unsafe { GetLocalTime() };
    if secs {
        format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
    } else {
        format!("{:02}:{:02}", t.wHour, t.wMinute)
    }
}

fn date_text() -> String {
    let t = unsafe { GetLocalTime() };
    let d = t.wDayOfWeek as usize % 7;
    let m = (t.wMonth as usize).clamp(1, 12) - 1;
    if langue() == config::Langue::Fr {
        let days = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];
        let months = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
        format!("{} {} {}", days[d], t.wDay, months[m])
    } else {
        let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        format!("{} {} {}", days[d], months[m], t.wDay)
    }
}

fn long_date() -> String {
    let t = unsafe { GetLocalTime() };
    let d = t.wDayOfWeek as usize % 7;
    let m = (t.wMonth as usize).clamp(1, 12) - 1;
    if langue() == config::Langue::Fr {
        let days = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
        let months = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
        format!("{} {} {}", days[d], t.wDay, months[m])
    } else {
        let days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        format!("{}, {} {}", days[d], months[m], t.wDay)
    }
}

/// Nom du .exe de la fenêtre au premier plan (en minuscules), hors fenêtres de Ferrisdesk.
fn foreground_app() -> Option<String> {
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(proc);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_lowercase();
        // Le bureau et la barre des tâches ne comptent pas.
        (name != "explorer.exe").then_some(name)
    }
}

/// Une appli en plein écran (jeu, vidéo, présentation) sur l'écran de l'îlot ?
pub(crate) fn fullscreen_app(mon: &RECT) -> bool {
    unsafe {
        if let Ok(st) = SHQueryUserNotificationState() {
            // (Pas QUNS_BUSY : un fond d'écran animé suffit à le déclencher.)
            if st == QUNS_RUNNING_D3D_FULL_SCREEN || st == QUNS_PRESENTATION_MODE {
                // Sur cet écran-ci ? (les autres écrans gardent leur îlot et leur dock)
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
                return mi.rcMonitor == *mon;
            }
        }
        // Fenêtre sans bordure qui couvre tout l'écran (navigateur en F11, jeux fenêtrés...).
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut cls = [0u16; 32];
        let n = GetClassNameW(fg, &mut cls);
        let c = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if c == "Progman" || c == "WorkerW" || c.starts_with("Ferrisdesk") {
            return false;
        }
        // Une fenêtre simplement agrandie (avec sa barre de titre) n'est pas du plein écran.
        if IsZoomed(fg).as_bool() || (GetWindowLongW(fg, GWL_STYLE) as u32 & WS_CAPTION.0) == WS_CAPTION.0 {
            return false;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(fg, &mut r);
        r.left <= mon.left && r.top <= mon.top && r.right >= mon.right && r.bottom >= mon.bottom
    }
}

// ---------------------------------------------------------------------------
// Couleurs

struct Look {
    bg: [u8; 3],
    alpha: f32,
    fg: [u8; 3],
    accent: [u8; 3],
}

fn look() -> Look {
    let c = config::get();
    let a = c.ilot_opacite as f32 / 100.0;
    let accent = reglages::accent();
    match c.ilot_couleur {
        IlotCouleur::Noir => Look { bg: [0, 0, 0], alpha: a, fg: [255, 255, 255], accent },
        IlotCouleur::Graphite => Look { bg: [42, 42, 46], alpha: a, fg: [255, 255, 255], accent },
        IlotCouleur::Clair => Look { bg: [246, 246, 248], alpha: a, fg: [22, 22, 26], accent },
        IlotCouleur::Accent => Look {
            bg: [(accent[0] as f32 * 0.55) as u8, (accent[1] as f32 * 0.55) as u8, (accent[2] as f32 * 0.55) as u8],
            alpha: a,
            fg: [255, 255, 255],
            accent: [255, 255, 255],
        },
        IlotCouleur::Translucide => Look { bg: [16, 16, 20], alpha: a * 0.55, fg: [255, 255, 255], accent },
    }
}

fn timer_color(t: &Timer) -> [u8; 3] {
    match t.mode {
        Mode::Pomodoro if t.focus => [255, 99, 71],
        Mode::Pomodoro => [52, 199, 89],
        Mode::Minuteur => [255, 159, 10],
        Mode::Chrono => [10, 132, 255],
    }
}

fn hit(r: R4, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

impl Island {
    fn style(&self) -> IlotStyle {
        config::get().ilot_style
    }

    fn update_clip_listener(&mut self) {
        let garder = config::get().ilot_presse;
        let want = garder && self.chef;
        unsafe {
            if want && !self.clip_listening {
                self.clip_listening = AddClipboardFormatListener(self.hwnd).is_ok();
            } else if !want && self.clip_listening {
                let _ = RemoveClipboardFormatListener(self.hwnd);
                self.clip_listening = false;
                if !garder {
                    extras::clip_clear();
                }
            }
        }
    }

    /// Onglets du panneau (selon les options).
    fn pages(&self) -> Vec<(u8, char)> {
        let cfg = config::get();
        let mut v = vec![(0, IC_HOME), (5, IC_APPS), (1, IC_TIMER)];
        if cfg.ilot_etagere {
            v.push((2, IC_SHELF));
        }
        if cfg.ilot_presse {
            v.push((3, IC_CLIP));
        }
        if cfg.ilot_meteo {
            v.push((6, IC_CLOUD));
        }
        // Le dock laisse l'heure ou la zone de notification à l'îlot.
        if trayhost::running() && !(cfg.dock_zone && cfg.dock_heure) {
            v.push((8, IC_NOTIF));
        }
        v.push((7, IC_SYS));
        v.push((4, IC_CTRL));
        v
    }

    /// Calcule l'écran, l'échelle et la place de la fenêtre.
    fn relayout(&mut self) {
        let cfg = config::get();
        let Some(e) = ecrans::par_cle(&self.ecran) else { return };
        self.k = e.echelle * cfg.ilot_taille as f32 / 100.0;
        self.mon = e.rect;
        let k = self.k;
        let mw = self.mon.right - self.mon.left;
        let (w, h) = if cfg.ilot_style == IlotStyle::Barre { (mw, (290.0 * k) as i32) } else { ((560.0 * k) as i32, (262.0 * k) as i32) };
        let x = if cfg.ilot_style == IlotStyle::Barre {
            self.mon.left
        } else {
            match cfg.ilot_position {
                IlotPosition::Gauche => self.mon.left + (16.0 * k) as i32,
                IlotPosition::Centre => self.mon.left + (mw - w) / 2,
                IlotPosition::Droite => self.mon.right - w - (16.0 * k) as i32,
            }
        };
        self.win = (x, self.mon.top, w, h);
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
    }

    fn collapsed_h(&self) -> f32 {
        if self.style() == IlotStyle::Barre {
            30.0 * self.k
        } else {
            32.0 * self.k
        }
    }

    fn expanded_size(&self) -> (f32, f32) {
        (440.0 * self.k, 236.0 * self.k)
    }

    /// Éléments de la pilule repliée, avec leur largeur.
    fn items(&mut self) -> Vec<(u8, f32)> {
        let cfg = config::get();
        let k = self.k;
        let mut out = Vec::new();
        let vol_flash = self.vol_flash.is_some_and(|t| t.elapsed().as_millis() < 1500);
        let clip_flash = self.clip_flash.is_some_and(|t| t.elapsed().as_millis() < 1500);
        if vol_flash {
            out.push((4u8, 86.0 * k));
        } else if clip_flash {
            out.push((7, 20.0 * k + self.bold.measure(tr("Copié", "Copied"), 12.5 * k)));
        } else if cfg.ilot_media && self.media.present() {
            let max = if self.timer.is_some() { 120.0 } else { 190.0 } * k;
            let tw = self.bold.measure(&self.media.title, 12.5 * k).min(max);
            out.push((1, 20.0 * k + 8.0 * k + tw));
        }
        let mut clock = self.clock.clone();
        if cfg.ilot_date {
            clock = format!("{}  {}", date_text(), clock);
        }
        // Applis épinglées autour de l'heure (indices 100+ dans `pill_apps`).
        self.pill_apps = cfg.ilot_pilule_gauche.iter().chain(cfg.ilot_pilule_droite.iter()).cloned().collect();
        let nl = cfg.ilot_pilule_gauche.len();
        for i in 0..nl.min(40) {
            out.push((100 + i as u8, 20.0 * k));
        }
        out.push((2, self.bold.measure(&clock, 13.0 * k)));
        for i in nl..self.pill_apps.len().min(40) {
            out.push((100 + i as u8, 20.0 * k));
        }
        if let Some(t) = &self.timer {
            let txt = if self.timer_done.is_some() { tr("Terminé", "Done").to_string() } else { t.text(false) };
            out.push((5, 22.0 * k + self.bold.measure(&txt, 12.5 * k)));
        }
        if cfg.ilot_etagere && !self.shelf.is_empty() {
            out.push((6, 20.0 * k + self.text.measure(&self.shelf.len().to_string(), 12.0 * k)));
        }
        if cfg.ilot_meteo {
            if let Some(m) = crate::sysinfo::meteo() {
                out.push((8, 22.0 * k + self.bold.measure(&format!("{:.0}°", m.temp), 12.5 * k)));
            }
        }
        if cfg.ilot_perf {
            let p = crate::sysinfo::perf();
            out.push((9, self.text.measure(&perf_text(&p), 11.5 * k)));
        }
        if cfg.ilot_batterie {
            if let Some((p, _)) = media::battery() {
                out.push((3, 24.0 * k + self.text.measure(&format!("{p}%"), 12.0 * k)));
            }
        }
        out
    }

    fn collapsed_w(&mut self) -> f32 {
        let k = self.k;
        let items = self.items();
        let gap = 14.0 * k;
        let content: f32 = items.iter().map(|i| i.1).sum::<f32>() + gap * (items.len().saturating_sub(1)) as f32;
        let min = if self.style() == IlotStyle::Encoche { 190.0 } else { 110.0 } * k;
        (content + 36.0 * k).max(min)
    }

    /// Taille visée de la forme (pilule/encoche), ou du panneau sous la barre.
    fn target(&mut self) -> (f32, f32) {
        let k = self.k;
        if self.line {
            return (110.0 * k, 5.0 * k);
        }
        if self.style() == IlotStyle::Barre {
            let (ew, eh) = self.expanded_size();
            return if self.expanded { (ew, eh) } else { (ew, 0.0) };
        }
        if self.expanded {
            self.expanded_size()
        } else {
            let hv = self.hover_t;
            (self.collapsed_w() + 8.0 * k * hv, self.collapsed_h() + 2.0 * k * hv)
        }
    }

    fn start_anim(&mut self) {
        if !self.timer_on {
            unsafe { SetTimer(self.hwnd, ANIM_TIMER, 15, None) };
            self.timer_on = true;
        }
    }

    /// Garde le panneau ouvert un moment, même sans la souris.
    fn hold_open(&mut self, secs: u64) {
        self.expanded = true;
        self.line = false;
        self.left_at = Some(Instant::now() + Duration::from_secs(secs));
        self.start_anim();
    }

    fn tick(&mut self) {
        let cfg = config::get();
        // Replier le panneau peu après que la souris le quitte.
        if let Some(t) = self.left_at {
            let ms = Instant::now().saturating_duration_since(t).as_millis();
            let busy = self.drag_vol || self.drag_bright;
            if self.expanded && !busy && ms > 650 {
                self.expanded = false;
            }
            if cfg.ilot_ligne && !self.expanded && !self.hover && ms > 1300 {
                self.line = true;
            }
        }
        let ht = if self.hover && !self.line { 1.0 } else { 0.0 };
        self.hover_t += (ht - self.hover_t) * 0.25;
        let hover_moving = (ht - self.hover_t).abs() > 0.01;
        let (tw, th) = self.target();
        let mut moving = self.w.step(tw);
        moving |= self.h.step(th);
        moving |= self.open.step(if self.expanded { 100.0 } else { 0.0 });
        let flash = self.vol_flash.is_some_and(|t| t.elapsed().as_millis() < 1600) || self.clip_flash.is_some_and(|t| t.elapsed().as_millis() < 1600);
        let waiting = self.left_at.is_some_and(|t| Instant::now().saturating_duration_since(t).as_millis() < 1400) && (self.expanded || cfg.ilot_ligne);
        // Le chronomètre affiche les dixièmes quand son onglet est ouvert.
        let live_chrono = self.expanded && self.page == 1 && self.timer.as_ref().is_some_and(|t| t.mode == Mode::Chrono && t.running);
        self.draw();
        if !moving && !hover_moving && !flash && !waiting && !live_chrono {
            unsafe {
                let _ = KillTimer(self.hwnd, ANIM_TIMER);
            }
            self.timer_on = false;
        }
    }

    /// Appelé chaque seconde : heure, minuteur, plein écran.
    fn slow_tick(&mut self) {
        let cfg = config::get();
        let fg = foreground_app();
        if let Some(a) = &fg {
            self.last_app = a.clone();
        }
        let quiet = fg.as_ref().is_some_and(|a| cfg.ilot_discret.contains(a));
        let hide = quiet || (cfg.ilot_plein_ecran && fullscreen_app(&self.mon));
        if hide != self.hidden {
            self.hidden = hide;
            unsafe {
                let _ = ShowWindow(self.hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
        if !hide {
            // Reste au-dessus (une autre fenêtre « toujours visible » a pu passer devant).
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        if !self.chef && self.timer.is_some() {
            self.start_anim();
        }
        if let Some(t) = self.timer.as_mut().filter(|_| self.chef) {
            match t.update(cfg.pomodoro_travail, cfg.pomodoro_pause) {
                Some(TimerEvent::Finished) => {
                    self.timer_done = Some(Instant::now());
                    self.page = 1;
                    if cfg.ilot_son {
                        extras::chime();
                    }
                    self.hold_open(6);
                }
                Some(TimerEvent::PhaseChanged) => {
                    if cfg.ilot_son {
                        extras::chime();
                    }
                    self.page = 1;
                    self.hold_open(4);
                }
                None => {}
            }
            self.start_anim();
        }
        // « Terminé » s'efface au bout d'un moment.
        if self.chef && self.timer_done.is_some_and(|t| t.elapsed().as_secs() > 30) && !self.expanded {
            self.timer = None;
            self.timer_done = None;
            self.start_anim();
        }
        let c = clock_text(cfg.ilot_secondes);
        if c != self.clock {
            self.clock = c;
            self.start_anim();
        }
    }

    // --- actions ------------------------------------------------------------

    fn perform(&mut self, a: Act) {
        let cfg = config::get();
        match a {
            Act::Tab(p) => {
                self.page = p;
                if p == 4 {
                    extras::controls_refresh(self.hwnd, WM_ISLAND_CTRL);
                }
            }
            Act::Prev => media::send(Cmd::Prev),
            Act::Play => media::send(Cmd::PlayPause),
            Act::Next => media::send(Cmd::Next),
            Act::Mute => {
                media::toggle_mute();
                self.vol = media::volume().unwrap_or(self.vol);
            }
            Act::Start(m) => {
                self.timer = Some(Timer::countdown(m));
                self.timer_done = None;
            }
            Act::Pomodoro => {
                self.timer = Some(Timer::pomodoro(cfg.pomodoro_travail));
                self.timer_done = None;
            }
            Act::Chrono => {
                self.timer = Some(Timer::chrono());
                self.timer_done = None;
            }
            Act::Pause => {
                if let Some(t) = &mut self.timer {
                    t.toggle_pause();
                }
            }
            Act::Stop => {
                self.timer = None;
                self.timer_done = None;
            }
            Act::AddMin => {
                if let Some(t) = &mut self.timer {
                    t.add_minute();
                }
            }
            Act::Restart => {
                if let Some(t) = &self.timer {
                    let m = (t.total.as_secs() / 60).max(1) as u32;
                    self.timer = Some(Timer::countdown(m));
                    self.timer_done = None;
                }
            }
            Act::ShelfClear => {
                self.shelf.clear();
                self.shelf_items.clear();
                extras::shelf_save(&self.shelf);
            }
            Act::Clip(i) => {
                extras::clip_copy(self.hwnd, i);
                self.clip_flash = Some(Instant::now());
            }
            Act::ClipClear => extras::clip_clear(),
            Act::Wifi => extras::toggle_radio(true, self.hwnd, WM_ISLAND_CTRL),
            Act::Bt => extras::toggle_radio(false, self.hwnd, WM_ISLAND_CTRL),
            Act::Dark => extras::toggle_dark_mode(),
            Act::Shot => {
                self.expanded = false;
                extras::open_uri(w!("ms-screenclip:"));
            }
            Act::Lock => extras::lock_pc(),
            Act::Settings => extras::open_uri(w!("ms-settings:")),
            Act::App(i) => {
                if let Some(id) = cfg.ilot_apps.get(i) {
                    launch_app(id);
                    self.expanded = false;
                }
            }
            Act::PillApp(i) => {
                if let Some(id) = self.pill_apps.get(i).cloned() {
                    launch_app(&id);
                }
            }
            Act::Centre => extras::keys(&[0x5B, b'N' as u16]), // Win + N
            Act::AppAdd | Act::ShelfItem(_) | Act::Notif(_) => {}
        }
        self.start_anim();
    }

    fn add_to_shelf(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if !self.shelf.contains(&p) {
                self.shelf.insert(0, p.clone());
                self.shelf_items.insert(0, stash::load_item(p));
            }
        }
        self.shelf.truncate(SHELF_MAX);
        self.shelf_items.truncate(SHELF_MAX);
        extras::shelf_save(&self.shelf);
    }

    fn remove_from_shelf(&mut self, i: usize) {
        if i < self.shelf.len() {
            self.shelf.remove(i);
            self.shelf_items.remove(i);
            extras::shelf_save(&self.shelf);
        }
    }

    /// Retire de l'étagère les fichiers qui n'existent plus (déplacés, supprimés).
    fn prune_shelf(&mut self) {
        let keep: Vec<bool> = self.shelf.iter().map(|p| p.exists()).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let mut i = 0;
        self.shelf.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        let mut j = 0;
        self.shelf_items.retain(|_| {
            j += 1;
            keep[j - 1]
        });
        extras::shelf_save(&self.shelf);
    }

    // --- dessin -------------------------------------------------------------

    fn draw(&mut self) {
        let cfg = config::get();
        let k = self.k;
        let lk = look();
        let (cw, ch) = (self.canvas.w as f32, self.canvas.h as f32);
        self.canvas.px.fill(0);
        self.buttons.clear();
        self.vol_track = None;
        self.bright_track = None;
        let style = cfg.ilot_style;
        let e = (self.open.x / 100.0).clamp(0.0, 1.0);

        if style == IlotStyle::Barre {
            let bar_h = self.collapsed_h();
            if self.line {
                let lw = self.w.x;
                self.hit_band((cw - lw) / 2.0 - 30.0 * k, 0.0, lw + 60.0 * k, 16.0 * k);
                self.canvas.fill_round_rect((cw - lw) / 2.0, 0.0, lw, self.h.x.max(3.0 * k), 2.5 * k, lk.bg, lk.alpha.max(0.6));
            } else {
                self.canvas.fill_round_rect(0.0, 0.0, cw, bar_h, 0.0, lk.bg, lk.alpha);
                self.draw_bar_items(&lk, bar_h);
                if self.h.x > 2.0 {
                    let (pw, ph) = (self.w.x, self.h.x);
                    let px = (cw - pw) / 2.0;
                    let py = bar_h + 6.0 * k;
                    self.canvas.fill_round_rect(px, py, pw, ph.min(ch - py), 22.0 * k, lk.bg, lk.alpha.max(0.85));
                    if e > 0.05 {
                        self.draw_panel(&lk, (px, py, pw, ph), e);
                    }
                }
            }
            self.present();
            return;
        }

        let (w, h) = (self.w.x.max(1.0), self.h.x.max(1.0));
        let x = match cfg.ilot_position {
            IlotPosition::Gauche => 0.0,
            IlotPosition::Centre => (cw - w) / 2.0,
            IlotPosition::Droite => cw - w,
        };
        let notch = style == IlotStyle::Encoche;
        let y = if notch { 0.0 } else if self.line { 3.0 * k } else { 6.0 * k };

        if self.line {
            // Bande presque invisible autour de la ligne, pour l'attraper à la souris.
            self.hit_band(x - 30.0 * k, 0.0, w + 60.0 * k, 18.0 * k);
        }
        let r = if self.line { h / 2.0 } else { (h / 2.0).min(16.0 * k + 10.0 * k * e) };
        if notch {
            // Encoche : collée en haut, coins du bas arrondis, et deux petits
            // congés qui la raccordent au bord de l'écran.
            self.canvas.fill_round_rect(x, -r, w, h + r, r, lk.bg, lk.alpha);
            if !self.line {
                self.ears(x, w, 8.0 * k, lk.bg, lk.alpha);
            }
        } else {
            self.canvas.fill_round_rect(x, y, w, h, r, lk.bg, lk.alpha);
        }
        if self.line {
            self.present();
            return;
        }
        let shape = (x, y, w, h);
        if e < 0.95 {
            self.draw_items(&lk, shape, 1.0 - e);
        }
        if e > 0.05 {
            self.draw_panel(&lk, shape, e);
        }
        self.present();
    }

    /// Bande de pixels quasi transparents (alpha 1/255) : invisible, mais elle
    /// reçoit la souris.
    fn hit_band(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.canvas.fill_round_rect(x, y, w, h, 0.0, [0, 0, 0], 1.5 / 255.0);
    }

    fn ears(&mut self, x: f32, w: f32, e: f32, rgb: [u8; 3], a: f32) {
        for (cx, from, to) in [(x - e, x - e, x), (x + w + e, x + w, x + w + e)] {
            for yy in 0..(e.ceil() as i32) {
                for xx in (from.floor() as i32)..(to.ceil() as i32) {
                    let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let d = ((px - cx).powi(2) + (py - e).powi(2)).sqrt();
                    let cov = (d - e + 0.5).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.canvas.blend(xx, yy, rgb, a * cov);
                    }
                }
            }
        }
    }

    /// Icône de la police de Windows, centrée en (cx, cy).
    fn glyph(&mut self, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], op: f32) {
        let s = ch.to_string();
        let w = self.icons.measure(&s, px);
        let asc = self.icons.ascent(px);
        let all = |_: i32, _: i32| true;
        self.icons.draw(&mut self.canvas, cx - w / 2.0, cy - asc + px / 2.0, &s, px, rgb, op, &all);
    }

    #[allow(clippy::too_many_arguments)]
    fn label(&mut self, bold: bool, x: f32, y: f32, s: &str, px: f32, rgb: [u8; 3], op: f32) {
        let all = |_: i32, _: i32| true;
        let t = if bold { &mut self.bold } else { &mut self.text };
        t.draw(&mut self.canvas, x, y, s, px, rgb, op, &all);
    }

    /// Anneau de progression (départ en haut, sens des aiguilles).
    #[allow(clippy::too_many_arguments)]
    fn ring(&mut self, cx: f32, cy: f32, r: f32, width: f32, frac: f32, rgb: [u8; 3], track: [u8; 3], op: f32) {
        let half = width / 2.0;
        let (x0, x1) = ((cx - r - width).floor() as i32, (cx + r + width).ceil() as i32);
        let (y0, y1) = ((cy - r - width).floor() as i32, (cy + r + width).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.canvas.h) {
            for xx in x0.max(0)..x1.min(self.canvas.w) {
                let (dx, dy) = (xx as f32 + 0.5 - cx, yy as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (half - (d - r).abs() + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let ang = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
                if ang <= frac {
                    self.canvas.blend(xx, yy, rgb, cov * op);
                } else {
                    self.canvas.blend(xx, yy, track, cov * op * 0.18);
                }
            }
        }
    }

    /// Bouton rond : fond léger (plus marqué au survol) + icône.
    #[allow(clippy::too_many_arguments)]
    fn icon_button(&mut self, act: Act, r: R4, ch: char, px: f32, lk: &Look, op: f32, e: f32) {
        let hot = self.hover_act == Some(act);
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, r.3.min(r.2) / 2.0, lk.fg, (if hot { 0.20 } else { 0.10 }) * op);
        self.glyph(ch, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, px, lk.fg, op);
        if e > 0.9 {
            self.buttons.push((r, act));
        }
    }

    /// Bouton avec texte (puce).
    #[allow(clippy::too_many_arguments)]
    fn chip(&mut self, act: Act, r: R4, label: &str, lk: &Look, op: f32, e: f32, filled: Option<[u8; 3]>) {
        let k = self.k;
        let hot = self.hover_act == Some(act);
        match filled {
            Some(c) => self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, c, (if hot { 1.0 } else { 0.85 }) * op),
            None => self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, lk.fg, (if hot { 0.20 } else { 0.10 }) * op),
        }
        let fs = 12.0 * k;
        let tw = self.text.measure(label, fs);
        let col = if filled.is_some() { [255, 255, 255] } else { lk.fg };
        let asc = self.text.ascent(fs);
        self.label(false, r.0 + (r.2 - tw) / 2.0, r.1 + r.3 / 2.0 - asc * 0.62, label, fs, col, op);
        if e > 0.9 {
            self.buttons.push((r, act));
        }
    }

    /// Contenu de la pilule repliée.
    fn draw_items(&mut self, lk: &Look, shape: R4, op: f32) {
        let k = self.k;
        let items = self.items();
        let gap = 14.0 * k;
        let content: f32 = items.iter().map(|i| i.1).sum::<f32>() + gap * (items.len().saturating_sub(1)) as f32;
        let mut x = shape.0 + (shape.2 - content) / 2.0;
        let cy = shape.1 + self.collapsed_h() / 2.0;
        self.draw_row(lk, &items, &mut x, cy, gap, op);
    }

    /// Barre : morceau à gauche, heure au centre, le reste à droite.
    fn draw_bar_items(&mut self, lk: &Look, bar_h: f32) {
        let k = self.k;
        let items = self.items();
        let cy = bar_h / 2.0;
        let cw = self.canvas.w as f32;
        let right: Vec<(u8, f32)> = items.iter().copied().filter(|i| matches!(i.0, 3 | 5 | 6 | 8 | 9)).collect();
        let mut rx = cw - 16.0 * k - right.iter().map(|i| i.1 + 14.0 * k).sum::<f32>() + 14.0 * k;
        self.draw_row(lk, &right, &mut rx, cy, 14.0 * k, 1.0);
        for it in items.into_iter().filter(|i| matches!(i.0, 1 | 2 | 4 | 7)) {
            let mut x = if it.0 == 2 { (cw - it.1) / 2.0 } else { 16.0 * k };
            self.draw_row(lk, &[it], &mut x, cy, 0.0, 1.0);
        }
    }

    fn draw_row(&mut self, lk: &Look, items: &[(u8, f32)], x: &mut f32, cy: f32, gap: f32, op: f32) {
        let k = self.k;
        let cfg = config::get();
        for &(kind, w) in items {
            match kind {
                1 => {
                    let s = 20.0 * k;
                    self.art(*x, cy - s / 2.0, s, 5.0 * k, op, lk);
                    let tx = *x + s + 8.0 * k;
                    let maxw = w - s - 8.0 * k;
                    let title = fit(&mut self.bold, &self.media.title, 12.5 * k, maxw);
                    self.label(true, tx, cy - 12.5 * k * 0.68, &title, 12.5 * k, lk.fg, op);
                }
                2 => {
                    let mut clock = self.clock.clone();
                    if cfg.ilot_date {
                        clock = format!("{}  {}", date_text(), clock);
                    }
                    self.label(true, *x, cy - 13.0 * k * 0.68, &clock, 13.0 * k, lk.fg, op);
                }
                3 => {
                    if let Some((p, charging)) = media::battery() {
                        let (bw, bh) = (19.0 * k, 9.5 * k);
                        let by = cy - bh / 2.0;
                        self.canvas.fill_round_rect(*x, by, bw, bh, 2.5 * k, lk.fg, 0.45 * op);
                        self.canvas.fill_round_rect(*x + 1.2 * k, by + 1.2 * k, bw - 2.4 * k, bh - 2.4 * k, 1.8 * k, lk.bg, op);
                        let col = if charging { [52, 199, 89] } else if p <= 20 { [255, 69, 58] } else { lk.fg };
                        let fill = (bw - 3.6 * k) * p as f32 / 100.0;
                        self.canvas.fill_round_rect(*x + 1.8 * k, by + 1.8 * k, fill, bh - 3.6 * k, 1.2 * k, col, op);
                        self.canvas.fill_round_rect(*x + bw + 0.6 * k, cy - 2.0 * k, 1.6 * k, 4.0 * k, 0.8 * k, lk.fg, 0.45 * op);
                        self.label(false, *x + 24.0 * k, cy - 12.0 * k * 0.68, &format!("{p}%"), 12.0 * k, lk.fg, 0.85 * op);
                    }
                }
                4 => {
                    let (v, mute) = self.vol;
                    self.glyph(if mute { IC_MUTE } else { IC_VOL }, *x + 8.0 * k, cy, 13.0 * k, lk.fg, op);
                    let tx = *x + 20.0 * k;
                    let tw = 44.0 * k;
                    self.canvas.fill_round_rect(tx, cy - 2.0 * k, tw, 4.0 * k, 2.0 * k, lk.fg, 0.25 * op);
                    let fill = if mute { 0.0 } else { v };
                    self.canvas.fill_round_rect(tx, cy - 2.0 * k, tw * fill, 4.0 * k, 2.0 * k, lk.fg, op);
                    let pct = format!("{}", (v * 100.0).round() as i32);
                    self.label(false, tx + tw + 6.0 * k, cy - 11.5 * k * 0.68, &pct, 11.5 * k, lk.fg, 0.85 * op);
                }
                5 => {
                    if let Some(t) = self.timer.clone() {
                        let col = timer_color(&t);
                        let frac = if t.mode == Mode::Chrono { t.progress() } else { 1.0 - t.progress() };
                        self.ring(*x + 8.0 * k, cy, 6.5 * k, 2.4 * k, frac, col, lk.fg, op);
                        let done = self.timer_done.is_some();
                        let txt = if done { tr("Terminé", "Done").to_string() } else { t.text(false) };
                        self.label(true, *x + 22.0 * k, cy - 12.5 * k * 0.68, &txt, 12.5 * k, if done { col } else { lk.fg }, op);
                    }
                }
                6 => {
                    self.glyph(IC_SHELF, *x + 8.0 * k, cy, 13.0 * k, lk.fg, op * 0.9);
                    let n = self.shelf.len().to_string();
                    self.label(false, *x + 20.0 * k, cy - 12.0 * k * 0.68, &n, 12.0 * k, lk.fg, 0.85 * op);
                }
                8 => {
                    if let Some(m) = crate::sysinfo::meteo() {
                        weather_icon(&mut self.canvas, *x + 8.0 * k, cy, 15.0 * k, m.code, m.day, lk.fg, op);
                        self.label(true, *x + 22.0 * k, cy - 12.5 * k * 0.68, &format!("{:.0}°", m.temp), 12.5 * k, lk.fg, op);
                    }
                }
                9 => {
                    let p = crate::sysinfo::perf();
                    self.label(false, *x, cy - 11.5 * k * 0.68, &perf_text(&p), 11.5 * k, lk.fg, 0.85 * op);
                }
                n if n >= 100 => {
                    let i = (n - 100) as usize;
                    if let Some(id) = self.pill_apps.get(i).cloned() {
                        let sz = 18.0 * k;
                        let r = (*x + 1.0 * k, cy - sz / 2.0, sz, sz);
                        if self.hover_act == Some(Act::PillApp(i)) {
                            self.canvas.fill_round_rect(r.0 - 3.0 * k, r.1 - 3.0 * k, sz + 6.0 * k, sz + 6.0 * k, 6.0 * k, lk.fg, 0.18 * op);
                        }
                        self.app_icon(&id, r.0, r.1, sz, op, lk);
                        // Cliquables seulement quand l'îlot est replié.
                        if self.open.x < 10.0 {
                            self.buttons.push(((r.0 - 3.0 * k, r.1 - 4.0 * k, sz + 6.0 * k, sz + 8.0 * k), Act::PillApp(i)));
                        }
                    }
                }
                7 => {
                    self.glyph(IC_COPY, *x + 8.0 * k, cy, 13.0 * k, [52, 199, 89], op);
                    self.label(true, *x + 20.0 * k, cy - 12.5 * k * 0.68, tr("Copié", "Copied"), 12.5 * k, lk.fg, op);
                }
                _ => {}
            }
            *x += w + gap;
        }
    }

    /// Pochette arrondie (ou une note de musique s'il n'y en a pas).
    fn art(&mut self, x: f32, y: f32, s: f32, r: f32, op: f32, lk: &Look) {
        if let Some(img) = self.media.art.clone() {
            let clip = move |px: i32, py: i32| {
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let cx = fx.max(x + r).min(x + s - r);
                let cy = fy.max(y + r).min(y + s - r);
                (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r
            };
            self.canvas.draw_image(&img, x as i32, y as i32, s as i32, op, &clip);
        } else {
            self.canvas.fill_round_rect(x, y, s, s, r, lk.fg, 0.14 * op);
            self.glyph(IC_HOME, x + s / 2.0, y + s / 2.0, s * 0.5, lk.fg, op * 0.9);
        }
    }

    /// Panneau déplié : onglets en haut, page en dessous.
    fn draw_panel(&mut self, lk: &Look, shape: R4, e: f32) {
        let k = self.k;
        let (sx, sy, sw, sh) = shape;
        let op = ((e - 0.35) / 0.65).clamp(0.0, 1.0);
        if op <= 0.0 {
            return;
        }
        let pages = self.pages();
        if !pages.iter().any(|p| p.0 == self.page) {
            self.page = 0;
        }
        let tw = 40.0 * k;
        let total = tw * pages.len() as f32 + 6.0 * k * (pages.len() as f32 - 1.0);
        let mut tx = sx + (sw - total) / 2.0;
        let ty = sy + 10.0 * k;
        for (p, ic) in pages {
            let r = (tx, ty, tw, 28.0 * k);
            let sel = self.page == p;
            let hot = self.hover_act == Some(Act::Tab(p));
            if sel || hot {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 14.0 * k, lk.fg, (if sel { 0.18 } else { 0.10 }) * op);
            }
            self.glyph(ic, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 14.0 * k, lk.fg, op * if sel { 1.0 } else { 0.6 });
            if e > 0.9 {
                self.buttons.push((r, Act::Tab(p)));
            }
            tx += tw + 6.0 * k;
        }
        let content = (sx + 18.0 * k, sy + 50.0 * k, sw - 36.0 * k, sh - 50.0 * k - 16.0 * k);
        match self.page {
            1 => self.page_timer(lk, content, op, e),
            2 => self.page_shelf(lk, content, op, e),
            3 => self.page_clip(lk, content, op, e),
            4 => self.page_controls(lk, content, op, e),
            5 => self.page_apps(lk, content, op, e),
            6 => self.page_weather(lk, content, op, e),
            7 => self.page_system(lk, content, op, e),
            8 => self.page_notifs(lk, content, op, e),
            _ => self.page_home(lk, content, op, e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn volume_row(&mut self, lk: &Look, x: f32, y: f32, w: f32, op: f32, e: f32) {
        let k = self.k;
        let (v, mute) = self.vol;
        let spk = (x - 4.0 * k, y - 11.0 * k, 24.0 * k, 22.0 * k);
        self.glyph(if mute { IC_MUTE } else { IC_VOL }, x + 8.0 * k, y, 14.0 * k, lk.fg, op * 0.9);
        if e > 0.9 {
            self.buttons.push((spk, Act::Mute));
        }
        let tx = x + 28.0 * k;
        let tw = (x + w - tx - 4.0 * k).max(10.0 * k);
        self.slider_bar(lk, tx, y, tw, if mute { 0.0 } else { v }, op);
        if e > 0.9 {
            self.vol_track = Some((tx, y - 11.0 * k, tw, 22.0 * k));
        }
    }

    fn slider_bar(&mut self, lk: &Look, x: f32, y: f32, w: f32, v: f32, op: f32) {
        let k = self.k;
        self.canvas.fill_round_rect(x, y - 2.5 * k, w, 5.0 * k, 2.5 * k, lk.fg, 0.22 * op);
        self.canvas.fill_round_rect(x, y - 2.5 * k, w * v, 5.0 * k, 2.5 * k, lk.fg, op);
        let kr = 6.5 * k;
        self.canvas.fill_round_rect(x + w * v - kr, y - kr, kr * 2.0, kr * 2.0, kr, lk.fg, op);
    }

    fn page_home(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let sub = 0.62 * op;
        let has_media = self.media.present() && config::get().ilot_media;
        if has_media {
            let s = 92.0 * k;
            self.art(cx, cy + 4.0 * k, s, 12.0 * k, op, lk);
            let col_x = cx + s + 16.0 * k;
            let col_w = (cx + cw - col_x).max(10.0 * k);
            let title = fit(&mut self.bold, &self.media.title.clone(), 15.0 * k, col_w);
            self.label(true, col_x, cy + 4.0 * k, &title, 15.0 * k, lk.fg, op);
            let artist = fit(&mut self.text, &self.media.artist.clone(), 12.5 * k, col_w);
            self.label(false, col_x, cy + 26.0 * k, &artist, 12.5 * k, lk.fg, sub);
            let by = cy + 54.0 * k;
            let mid = col_x + col_w / 2.0;
            let play = if self.media.playing { IC_PAUSE } else { IC_PLAY };
            for (i, (act, ic)) in [(Act::Prev, IC_PREV), (Act::Play, play), (Act::Next, IC_NEXT)].into_iter().enumerate() {
                let size = if act == Act::Play { 40.0 } else { 34.0 } * k;
                let bx = mid + (i as f32 - 1.0) * 50.0 * k;
                let r = (bx - size / 2.0, by + (40.0 * k - size) / 2.0, size, size);
                self.icon_button(act, r, ic, if act == Act::Play { 16.0 } else { 13.0 } * k, lk, op, e);
            }
        } else {
            let big = 38.0 * k;
            let clock = self.clock.clone();
            let w = self.bold.measure(&clock, big);
            self.label(true, cx + (cw - w) / 2.0, cy + 2.0 * k, &clock, big, lk.fg, op);
            let d = long_date();
            let dw = self.text.measure(&d, 13.0 * k);
            self.label(false, cx + (cw - dw) / 2.0, cy + 54.0 * k, &d, 13.0 * k, lk.fg, sub);
        }
        self.volume_row(lk, cx, cy + ch - 12.0 * k, cw, op, e);
    }

    fn page_timer(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let cfg = config::get();
        let Some(t) = self.timer.clone() else {
            // Choix : durées toutes prêtes, Pomodoro, chronomètre.
            let presets = [1u32, 3, 5, 10, 15, 25, 45, 60];
            let gap = 8.0 * k;
            let bw = (cw - gap * 3.0) / 4.0;
            let bh = 32.0 * k;
            for (i, m) in presets.iter().enumerate() {
                let (col, row) = ((i % 4) as f32, (i / 4) as f32);
                let r = (cx + col * (bw + gap), cy + row * (bh + gap), bw, bh);
                let label = if *m >= 60 { format!("{} h", m / 60) } else { format!("{m} min") };
                self.chip(Act::Start(*m), r, &label, lk, op, e, None);
            }
            let y3 = cy + 2.0 * (bh + gap) + 6.0 * k;
            let half = (cw - gap) / 2.0;
            let pomo = format!("Pomodoro {}/{}", cfg.pomodoro_travail, cfg.pomodoro_pause);
            self.chip(Act::Pomodoro, (cx, y3, half, bh + 4.0 * k), &pomo, lk, op, e, Some([200, 70, 50]));
            self.chip(Act::Chrono, (cx + half + gap, y3, half, bh + 4.0 * k), tr("Chronomètre", "Stopwatch"), lk, op, e, Some([10, 110, 220]));
            return;
        };
        let col = timer_color(&t);
        let r = (ch / 2.0 - 6.0 * k).min(48.0 * k);
        let (rcx, rcy) = (cx + r + 8.0 * k, cy + ch / 2.0);
        let frac = if t.mode == Mode::Chrono { t.progress() } else { 1.0 - t.progress() };
        self.ring(rcx, rcy, r, 7.0 * k, frac, col, lk.fg, op);
        self.glyph(IC_TIMER, rcx, rcy, 18.0 * k, col, op);
        let tx = rcx + r + 26.0 * k;
        let done = self.timer_done.is_some();
        let what = match t.mode {
            Mode::Pomodoro if t.focus => format!("{} · {}", tr("Concentration", "Focus"), t.rounds + 1),
            Mode::Pomodoro => tr("Pause", "Break").to_string(),
            Mode::Minuteur if done => tr("Terminé !", "Done!").to_string(),
            Mode::Minuteur => tr("Minuteur", "Timer").to_string(),
            Mode::Chrono => tr("Chronomètre", "Stopwatch").to_string(),
        };
        let paused = !t.running && !done;
        let what = if paused { format!("{what} · {}", tr("en pause", "paused")) } else { what };
        self.label(false, tx, cy + 6.0 * k, &what, 12.5 * k, lk.fg, 0.65 * op);
        let big = t.text(t.mode == Mode::Chrono);
        self.label(true, tx, cy + 24.0 * k, &big, 32.0 * k, if done { col } else { lk.fg }, op);
        let by = cy + 78.0 * k;
        let s = 36.0 * k;
        let mut bx = tx;
        let mut btns: Vec<(Act, char)> = Vec::new();
        if done {
            btns.push((Act::Restart, IC_RESTART));
        } else {
            btns.push((Act::Pause, if t.running { IC_PAUSE } else { IC_PLAY }));
            if t.mode == Mode::Minuteur {
                btns.push((Act::AddMin, IC_ADD));
            }
        }
        btns.push((Act::Stop, IC_STOP));
        for (a, ic) in btns {
            self.icon_button(a, (bx, by, s, s), ic, 14.0 * k, lk, op, e);
            bx += s + 10.0 * k;
        }
    }

    fn page_shelf(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        if self.shelf_items.is_empty() {
            let l1 = tr("Dépose des fichiers sur l'îlot", "Drop files on the island");
            let l2 = tr("pour les garder sous la main.", "to keep them close at hand.");
            for (i, l) in [l1, l2].into_iter().enumerate() {
                let w = self.text.measure(l, 13.0 * k);
                self.label(false, cx + (cw - w) / 2.0, cy + ch / 2.0 - 14.0 * k + i as f32 * 20.0 * k, l, 13.0 * k, lk.fg, 0.6 * op);
            }
            self.glyph(IC_SHELF, cx + cw / 2.0, cy + ch / 2.0 - 40.0 * k, 22.0 * k, lk.fg, 0.35 * op);
            return;
        }
        let n_all = self.shelf_items.len();
        let head = format!("{} {}", n_all, if n_all > 1 { tr("fichiers", "files") } else { tr("fichier", "file") });
        self.label(false, cx, cy + 2.0 * k, &head, 12.0 * k, lk.fg, 0.6 * op);
        let cl = tr("Vider", "Clear");
        let clw = self.text.measure(cl, 12.0 * k) + 22.0 * k;
        self.chip(Act::ShelfClear, (cx + cw - clw, cy - 4.0 * k, clw, 24.0 * k), cl, lk, op, e, None);
        let cell = 66.0 * k;
        let cols = ((cw / cell).floor() as usize).max(1);
        let gx = (cw - cols as f32 * cell) / 2.0;
        let gy = cy + 26.0 * k;
        let all = |_: i32, _: i32| true;
        let n = n_all.min(cols * 2);
        for i in 0..n {
            let (col, row) = ((i % cols) as f32, (i / cols) as f32);
            let r = (cx + gx + col * cell, gy + row * (cell - 6.0 * k), cell, cell - 6.0 * k);
            let act = Act::ShelfItem(i);
            if self.hover_act == Some(act) {
                self.canvas.fill_round_rect(r.0 + 2.0 * k, r.1, r.2 - 4.0 * k, r.3, 8.0 * k, lk.fg, 0.12 * op);
            }
            let icon_px = 32.0 * k;
            if let Some(icon) = self.shelf_items[i].icon.as_ref() {
                self.canvas.draw_image(icon, (r.0 + (cell - icon_px) / 2.0) as i32, (r.1 + 4.0 * k) as i32, icon_px as i32, op, &all);
            }
            let name = self.shelf_items[i].name.clone();
            let name = fit(&mut self.text, &name, 10.5 * k, cell - 6.0 * k);
            let w = self.text.measure(&name, 10.5 * k);
            self.label(false, r.0 + (cell - w) / 2.0, r.1 + 40.0 * k, &name, 10.5 * k, lk.fg, 0.9 * op);
            if e > 0.9 {
                self.buttons.push((r, act));
            }
        }
        if n_all > n {
            let more = format!("+{}", n_all - n);
            let w = self.text.measure(&more, 11.0 * k);
            self.label(false, cx + cw - w, cy + ch - 12.0 * k, &more, 11.0 * k, lk.fg, 0.6 * op);
        }
    }

    fn page_clip(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let list = extras::clip_list();
        if list.is_empty() {
            let l = tr("Rien de copié pour l'instant.", "Nothing copied yet.");
            let w = self.text.measure(l, 13.0 * k);
            self.label(false, cx + (cw - w) / 2.0, cy + ch / 2.0 - 4.0 * k, l, 13.0 * k, lk.fg, 0.6 * op);
            self.glyph(IC_CLIP, cx + cw / 2.0, cy + ch / 2.0 - 28.0 * k, 22.0 * k, lk.fg, 0.35 * op);
            return;
        }
        let note = tr("Clic = recopier · gardé en mémoire seulement", "Click = copy again · kept in memory only");
        self.label(false, cx, cy + 2.0 * k, note, 11.0 * k, lk.fg, 0.55 * op);
        let cl = tr("Effacer", "Clear");
        let clw = self.text.measure(cl, 12.0 * k) + 22.0 * k;
        self.chip(Act::ClipClear, (cx + cw - clw, cy - 4.0 * k, clw, 24.0 * k), cl, lk, op, e, None);
        let row_h = 27.0 * k;
        let top = cy + 26.0 * k;
        let max_rows = (((ch - 26.0 * k) / row_h).floor() as usize).max(1);
        for (i, t) in list.iter().take(max_rows).enumerate() {
            let r = (cx, top + i as f32 * row_h, cw, row_h - 3.0 * k);
            let act = Act::Clip(i);
            let hot = self.hover_act == Some(act);
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 7.0 * k, lk.fg, (if hot { 0.16 } else { 0.06 }) * op);
            let one_line: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
            let s = fit(&mut self.text, &one_line, 12.0 * k, cw - 20.0 * k);
            let asc = self.text.ascent(12.0 * k);
            self.label(false, r.0 + 10.0 * k, r.1 + r.3 / 2.0 - asc * 0.62, &s, 12.0 * k, lk.fg, 0.92 * op);
            if e > 0.9 {
                self.buttons.push((r, act));
            }
        }
    }

    fn page_controls(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, _ch) = c;
        let ctl = self.controls;
        let dark = extras::dark_mode();
        let tiles: [(Act, char, &str, Option<bool>); 6] = [
            (Act::Wifi, IC_WIFI, "Wi-Fi", ctl.wifi),
            (Act::Bt, IC_BT, "Bluetooth", ctl.bluetooth),
            (Act::Dark, IC_MOON, tr("Mode sombre", "Dark mode"), Some(dark)),
            (Act::Shot, IC_SHOT, tr("Capture", "Screenshot"), None),
            (Act::Lock, IC_LOCK, tr("Verrouiller", "Lock"), None),
            (Act::Settings, IC_CTRL, tr("Paramètres", "Settings"), None),
        ];
        let gap = 8.0 * k;
        let tw = (cw - 2.0 * gap) / 3.0;
        let th = 46.0 * k;
        for (i, (act, ic, label, state)) in tiles.into_iter().enumerate() {
            let (col, row) = ((i % 3) as f32, (i / 3) as f32);
            let r = (cx + col * (tw + gap), cy + row * (th + gap), tw, th);
            let on = state == Some(true);
            let missing = matches!(act, Act::Wifi | Act::Bt) && state.is_none();
            let hot = self.hover_act == Some(act);
            if on {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.accent, 0.92 * op);
            } else {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.fg, (if hot { 0.18 } else { 0.09 }) * op);
            }
            let fg = if on { [255, 255, 255] } else { lk.fg };
            let o = if missing { 0.35 * op } else { op };
            self.glyph(ic, r.0 + 20.0 * k, r.1 + th / 2.0, 15.0 * k, fg, o);
            let lab = fit(&mut self.text, label, 12.0 * k, tw - 44.0 * k);
            let asc = self.text.ascent(12.0 * k);
            self.label(false, r.0 + 38.0 * k, r.1 + th / 2.0 - asc * 0.62, &lab, 12.0 * k, fg, o);
            if e > 0.9 && !missing {
                self.buttons.push((r, act));
            }
        }
        let y = cy + 2.0 * (th + gap) + 14.0 * k;
        if let Some(b) = ctl.brightness {
            self.glyph(IC_SUN, cx + 8.0 * k, y, 14.0 * k, lk.fg, op * 0.9);
            let tx = cx + 28.0 * k;
            let tw = cw - 32.0 * k;
            self.slider_bar(lk, tx, y, tw, b as f32 / 100.0, op);
            if e > 0.9 {
                self.bright_track = Some((tx, y - 11.0 * k, tw, 22.0 * k));
            }
        } else {
            self.volume_row(lk, cx, y, cw, op, e);
        }
    }

    fn page_apps(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, _ch) = c;
        let apps = config::get().ilot_apps;
        let cell = 66.0 * k;
        let cols = ((cw / cell).floor() as usize).max(1);
        let gx = (cw - cols as f32 * cell) / 2.0;
        let all = |_: i32, _: i32| true;
        let n = apps.len().min(cols * 3 - 1);
        for idx in 0..=n {
            let (col, row) = ((idx % cols) as f32, (idx / cols) as f32);
            let r = (cx + gx + col * cell, cy + row * (cell - 8.0 * k), cell, cell - 8.0 * k);
            let act = if idx == n { Act::AppAdd } else { Act::App(idx) };
            if self.hover_act == Some(act) {
                self.canvas.fill_round_rect(r.0 + 2.0 * k, r.1, r.2 - 4.0 * k, r.3, 8.0 * k, lk.fg, 0.12 * op);
            }
            let icon_px = 30.0 * k;
            let (ix, iy) = (r.0 + (cell - icon_px) / 2.0, r.1 + 3.0 * k);
            let _ = &all;
            let name: String = if idx == n {
                self.canvas.fill_round_rect(ix, iy, icon_px, icon_px, 8.0 * k, lk.fg, 0.10 * op);
                self.glyph(IC_ADD, ix + icon_px / 2.0, iy + icon_px / 2.0, 13.0 * k, lk.fg, op * 0.8);
                tr("Ajouter", "Add").into()
            } else {
                let id = apps[idx].clone();
                self.app_icon(&id, ix, iy, icon_px, op, lk);
                // Petit point : appli aussi épinglée dans la pilule.
                let c = config::get();
                if c.ilot_pilule_gauche.contains(&id) || c.ilot_pilule_droite.contains(&id) {
                    self.canvas.fill_round_rect(ix + icon_px - 3.0 * k, iy - 2.0 * k, 6.0 * k, 6.0 * k, 3.0 * k, lk.accent, op);
                }
                self.app_name(&id)
            };
            let name = fit(&mut self.text, &name, 10.5 * k, cell - 6.0 * k);
            let w = self.text.measure(&name, 10.5 * k);
            self.label(false, r.0 + (cell - w) / 2.0, r.1 + 37.0 * k, &name, 10.5 * k, lk.fg, 0.9 * op);
            if e > 0.9 {
                self.buttons.push((r, act));
            }
        }
    }

    /// Les icônes de notification des applis (Steam, Discord...), comme dans le dock.
    fn page_notifs(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let icones = trayhost::icons();
        let cell = 40.0 * k;
        let cols = ((cw / cell) as usize).max(1);
        let n = icones.len().min(cols * 2);
        let gx = cx + (cw - n.clamp(1, cols) as f32 * cell) / 2.0;
        let all = |_: i32, _: i32| true;
        let mut nom = tr("Clic : ouvrir · clic droit : menu", "Click: open · right-click: menu").to_string();
        for (i, ic) in icones.iter().take(n).enumerate() {
            let r = (gx + (i % cols) as f32 * cell, cy + (i / cols) as f32 * cell, cell, cell);
            let act = Act::Notif(i);
            if self.hover_act == Some(act) {
                self.canvas.fill_round_rect(r.0 + 2.0 * k, r.1 + 2.0 * k, cell - 4.0 * k, cell - 4.0 * k, 7.0 * k, lk.fg, 0.14 * op);
                nom = ic.tip.lines().next().unwrap_or("").to_string();
            }
            if let Some(img) = &ic.icon {
                let t = 22.0 * k;
                self.canvas.draw_image(img, (r.0 + (cell - t) / 2.0) as i32, (r.1 + (cell - t) / 2.0) as i32, t as i32, op, &all);
            }
            if e > 0.9 {
                self.buttons.push((r, act));
            }
        }
        if n == 0 {
            nom = tr("Aucune icône pour l'instant.", "No icons yet.").into();
        }
        let nom = fit(&mut self.text, &nom, 11.5 * k, cw);
        let w = self.text.measure(&nom, 11.5 * k);
        self.label(false, cx + (cw - w) / 2.0, cy + cell * 2.0 + 6.0 * k, &nom, 11.5 * k, lk.fg, 0.7 * op);
        self.chip(Act::Centre, (cx, cy + ch - 32.0 * k, cw, 32.0 * k), tr("Notifications de Windows", "Windows notifications"), lk, op, e, None);
    }

    /// Icône d'une appli (raccourci système dessiné, ou icône du programme).
    fn app_icon(&mut self, id: &str, x: f32, y: f32, size: f32, op: f32, lk: &Look) {
        let k = self.k;
        match sys_app(id) {
            Some((_, ic)) => {
                self.canvas.fill_round_rect(x, y, size, size, size * 0.27, lk.accent, 0.85 * op);
                self.glyph(ic, x + size / 2.0, y + size / 2.0, size * 0.5, [255, 255, 255], op);
            }
            None => {
                let item = self.app_icons.entry(id.to_string()).or_insert_with(|| stash::load_item(PathBuf::from(id)));
                let all = |_: i32, _: i32| true;
                if let Some(img) = item.icon.as_ref() {
                    self.canvas.draw_image(img, x as i32, y as i32, size as i32, op, &all);
                } else {
                    self.canvas.fill_round_rect(x, y, size, size, 5.0 * k, lk.fg, 0.2 * op);
                }
            }
        }
    }

    fn app_name(&mut self, id: &str) -> String {
        match sys_app(id) {
            Some((label, _)) => label.into(),
            None => self.app_icons.entry(id.to_string()).or_insert_with(|| stash::load_item(PathBuf::from(id))).name.clone(),
        }
    }

    fn page_weather(&mut self, lk: &Look, c: R4, op: f32, _e: f32) {
        let k = self.k;
        let (cx, cy, cw, _ch) = c;
        let Some(m) = crate::sysinfo::meteo() else {
            let msg = if config::get().meteo_ville.is_empty() {
                tr("Choisis ta ville dans les réglages de l'îlot.", "Choose your city in the island settings.")
            } else {
                tr("Météo en cours de chargement…", "Loading the weather…")
            };
            let w = self.text.measure(msg, 13.0 * k);
            self.label(false, cx + (cw - w) / 2.0, cy + 60.0 * k, msg, 13.0 * k, lk.fg, 0.65 * op);
            return;
        };
        weather_icon(&mut self.canvas, cx + 26.0 * k, cy + 24.0 * k, 46.0 * k, m.code, m.day, lk.fg, op);
        let t = format!("{:.0}°", m.temp);
        self.label(true, cx + 62.0 * k, cy - 2.0 * k, &t, 34.0 * k, lk.fg, op);
        let tw = self.bold.measure(&t, 34.0 * k);
        let desc = crate::sysinfo::describe(m.code);
        self.label(false, cx + 70.0 * k + tw, cy + 6.0 * k, desc, 13.0 * k, lk.fg, 0.9 * op);
        let place = fit(&mut self.text, &m.place, 11.5 * k, cw - 80.0 * k - tw);
        self.label(false, cx + 70.0 * k + tw, cy + 26.0 * k, &place, 11.5 * k, lk.fg, 0.55 * op);
        // Prochaines heures
        let n = m.hours.len().max(1) as f32;
        let colw = cw / n;
        for (i, (h, temp, code)) in m.hours.iter().enumerate() {
            let x0 = cx + colw * i as f32;
            let mid = x0 + colw / 2.0;
            let hs = format!("{h:02}h");
            let w = self.text.measure(&hs, 11.0 * k);
            self.label(false, mid - w / 2.0, cy + 58.0 * k, &hs, 11.0 * k, lk.fg, 0.6 * op);
            weather_icon(&mut self.canvas, mid, cy + 86.0 * k, 18.0 * k, *code, (7..20).contains(h), lk.fg, op);
            let ts = format!("{temp:.0}°");
            let w = self.text.measure(&ts, 12.0 * k);
            self.label(false, mid - w / 2.0, cy + 100.0 * k, &ts, 12.0 * k, lk.fg, 0.9 * op);
        }
        // Prochains jours
        let days: Vec<_> = m.days.iter().skip(1).take(5).cloned().collect();
        let colw = cw / days.len().max(1) as f32;
        for (i, (day, code, max, min)) in days.iter().enumerate() {
            let x0 = cx + colw * i as f32;
            let wd = crate::agenda::weekday(*day);
            let name = if crate::i18n::langue() == config::Langue::Fr { ["lun", "mar", "mer", "jeu", "ven", "sam", "dim"][wd as usize] } else { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][wd as usize] };
            self.label(false, x0 + 4.0 * k, cy + 128.0 * k, name, 11.0 * k, lk.fg, 0.6 * op);
            weather_icon(&mut self.canvas, x0 + 38.0 * k, cy + 136.0 * k, 14.0 * k, *code, true, lk.fg, op);
            self.label(false, x0 + 50.0 * k, cy + 128.0 * k, &format!("{max:.0}°/{min:.0}°"), 11.0 * k, lk.fg, 0.85 * op);
        }
    }

    fn page_system(&mut self, lk: &Look, c: R4, op: f32, _e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let p = crate::sysinfo::perf();
        let rows: Vec<(&str, Option<f32>, String, &std::collections::VecDeque<f32>, [u8; 3])> = vec![
            (tr("Processeur", "CPU"), Some(p.cpu), format!("{:.0} %", p.cpu), &p.cpu_hist, [10, 132, 255]),
            (tr("Carte graphique", "GPU"), p.gpu, p.gpu.map(|g| format!("{g:.0} %")).unwrap_or("—".into()), &p.gpu_hist, [175, 82, 222]),
            ("RAM", Some(p.ram), format!("{:.1} / {:.0} Go", p.ram_used_gb, p.ram_total_gb), &p.ram_hist, [52, 199, 89]),
            (
                tr("Mémoire vidéo", "VRAM"),
                match (p.vram_used_gb, p.vram_total_gb) {
                    (Some(u), Some(t)) if t > 0.0 => Some(u / t * 100.0),
                    _ => None,
                },
                match (p.vram_used_gb, p.vram_total_gb) {
                    (Some(u), Some(t)) => format!("{u:.1} / {t:.0} Go"),
                    _ => "—".into(),
                },
                &p.vram_hist,
                [255, 159, 10],
            ),
        ];
        let rh = ch / 4.0;
        for (i, (name, pct, val, hist, col)) in rows.into_iter().enumerate() {
            let y = cy + rh * i as f32;
            self.label(false, cx, y + 2.0 * k, name, 12.0 * k, lk.fg, 0.75 * op);
            let vw = self.bold.measure(&val, 12.0 * k);
            self.label(true, cx + 118.0 * k - vw, y + 2.0 * k + 15.0 * k, &val, 12.0 * k, lk.fg, op);
            // Petit graphique de la dernière minute.
            let (gx, gw) = (cx + 130.0 * k, cw - 130.0 * k);
            let (gy, gh) = (y + 4.0 * k, rh - 10.0 * k);
            self.canvas.fill_round_rect(gx, gy, gw, gh, 5.0 * k, lk.fg, 0.06 * op);
            let n = hist.len();
            if n > 1 {
                let step = gw / 59.0;
                let x0 = gx + gw - step * (n - 1) as f32;
                let mut prev: Option<(f32, f32)> = None;
                for (j, v) in hist.iter().enumerate() {
                    let px = x0 + step * j as f32;
                    let py = gy + gh - gh * (v / 100.0).clamp(0.0, 1.0);
                    self.canvas.fill_round_rect(px - step / 2.0, py, step + 0.5, gy + gh - py, 0.0, col, 0.18 * op);
                    if let Some((ax, ay)) = prev {
                        self.canvas.line(ax, ay, px, py, 1.6 * k, col, op);
                    }
                    prev = Some((px, py));
                }
            }
            if pct.is_none() {
                let na = tr("non disponible", "not available");
                self.label(false, gx + 8.0 * k, gy + gh / 2.0 - 7.0 * k, na, 11.0 * k, lk.fg, 0.45 * op);
            }
        }
    }

    fn present(&mut self) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        unsafe {
            if self.surface.bits.is_null() || self.canvas.px.len() != (w * h) as usize {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let screen = GetDC(HWND::default());
            let dst = POINT { x: self.win.0, y: self.win.1 };
            let src = POINT { x: 0, y: 0 };
            let sz = SIZE { cx: w, cy: h };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, screen, Some(&dst), Some(&sz), self.surface.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            ReleaseDC(HWND::default(), screen);
        }
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Act> {
        self.buttons.iter().rev().find(|(r, _)| hit(*r, x, y)).map(|(_, a)| *a)
    }

    fn set_vol_from(&mut self, x: f32) {
        if let Some(t) = self.vol_track {
            let v = ((x - t.0) / t.2).clamp(0.0, 1.0);
            media::set_volume(v);
            self.vol = (v, false);
        }
    }

    fn set_bright_from(&mut self, x: f32) {
        if let Some(t) = self.bright_track {
            let v = ((x - t.0) / t.2).clamp(0.0, 1.0);
            let b = (v * 100.0).round() as u32;
            self.controls.brightness = Some(b);
            extras::brightness_set(b);
        }
    }
}

fn perf_text(p: &crate::sysinfo::Perf) -> String {
    format!("CPU {:.0}%  RAM {:.0}%", p.cpu, p.ram)
}

/// Raccourcis système de l'onglet Applis : (nom, icône).
fn sys_app(id: &str) -> Option<(&'static str, char)> {
    Some(match id {
        "sys:calc" => (tr("Calculatrice", "Calculator"), '\u{E8EF}'),
        "sys:taskmgr" => (tr("Gestionnaire", "Task Manager"), '\u{E9D9}'),
        "sys:desktop" => (tr("Bureau", "Desktop"), '\u{E7F4}'),
        "sys:explorer" => (tr("Explorateur", "Explorer"), '\u{E838}'),
        "sys:terminal" => ("Terminal", '\u{E756}'),
        "sys:settings" => (tr("Paramètres", "Settings"), '\u{E713}'),
        _ => return None,
    })
}

fn launch_app(id: &str) {
    match id {
        "sys:calc" => {
            extras::run("calc.exe");
        }
        "sys:taskmgr" => {
            extras::run("taskmgr.exe");
        }
        "sys:desktop" => extras::keys(&[0x5B, b'D' as u16]), // Win + D
        "sys:explorer" => {
            extras::run("explorer.exe");
        }
        "sys:terminal" => {
            if !extras::run("wt.exe") {
                extras::run("cmd.exe");
            }
        }
        "sys:settings" => extras::open_uri(w!("ms-settings:")),
        path => stash::open(std::path::Path::new(path)),
    }
}

/// Petit dessin météo : soleil, lune, nuage, pluie, neige, orage, brouillard.
#[allow(clippy::too_many_arguments)]
fn weather_icon(c: &mut Canvas, cx: f32, cy: f32, size: f32, code: u32, day: bool, fg: [u8; 3], op: f32) {
    let s = size / 20.0;
    let sun = [255, 196, 0];
    let cloud = |c: &mut Canvas, ox: f32, oy: f32, a: f32| {
        c.fill_round_rect(ox - 8.0 * s, oy - 1.0 * s, 16.0 * s, 7.0 * s, 3.5 * s, fg, a);
        c.fill_round_rect(ox - 6.0 * s, oy - 5.0 * s, 7.0 * s, 7.0 * s, 3.5 * s, fg, a);
        c.fill_round_rect(ox - 1.5 * s, oy - 7.0 * s, 9.0 * s, 9.0 * s, 4.5 * s, fg, a);
    };
    let clear = code <= 1;
    let partly = code == 2;
    if clear || partly {
        let (sx, sy) = if partly { (cx - 3.0 * s, cy - 3.0 * s) } else { (cx, cy) };
        if day {
            c.fill_round_rect(sx - 4.5 * s, sy - 4.5 * s, 9.0 * s, 9.0 * s, 4.5 * s, sun, op);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                c.line(sx + a.cos() * 6.5 * s, sy + a.sin() * 6.5 * s, sx + a.cos() * 9.0 * s, sy + a.sin() * 9.0 * s, 1.4 * s, sun, op);
            }
        } else {
            c.fill_round_rect(sx - 5.0 * s, sy - 5.0 * s, 10.0 * s, 10.0 * s, 5.0 * s, [230, 230, 245], op);
            c.fill_round_rect(sx - 2.0 * s, sy - 7.0 * s, 10.0 * s, 10.0 * s, 5.0 * s, [40, 40, 60], op);
        }
        if partly {
            cloud(c, cx + 2.0 * s, cy + 3.0 * s, op);
        }
        return;
    }
    cloud(c, cx, cy - 1.0 * s, op * 0.95);
    match code {
        51..=67 | 80..=82 => {
            for i in 0..3 {
                let x = cx - 5.0 * s + i as f32 * 5.0 * s;
                c.line(x, cy + 7.5 * s, x - 1.5 * s, cy + 11.0 * s, 1.4 * s, [90, 170, 255], op);
            }
        }
        71..=77 | 85 | 86 => {
            for i in 0..3 {
                let x = cx - 5.0 * s + i as f32 * 5.0 * s;
                c.fill_round_rect(x - 1.2 * s, cy + 8.0 * s, 2.4 * s, 2.4 * s, 1.2 * s, [220, 235, 255], op);
            }
        }
        95..=99 => {
            c.line(cx + 1.0 * s, cy + 6.0 * s, cx - 2.0 * s, cy + 9.5 * s, 1.6 * s, sun, op);
            c.line(cx - 2.0 * s, cy + 9.5 * s, cx + 2.0 * s, cy + 9.5 * s, 1.6 * s, sun, op);
            c.line(cx + 2.0 * s, cy + 9.5 * s, cx - 1.0 * s, cy + 13.0 * s, 1.6 * s, sun, op);
        }
        45 | 48 => {
            for i in 0..2 {
                let y = cy + 8.0 * s + i as f32 * 3.0 * s;
                c.line(cx - 8.0 * s, y, cx + 8.0 * s, y, 1.4 * s, fg, op * 0.7);
            }
        }
        _ => {}
    }
}

/// Raccourcit un texte avec « … » pour qu'il tienne dans `max_w`.
fn fit(t: &mut Text, s: &str, px: f32, max_w: f32) -> String {
    if t.measure(s, px) <= max_w {
        return s.to_string();
    }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let c = format!("{}…", chars.iter().collect::<String>().trim_end());
        if t.measure(&c, px) <= max_w {
            return c;
        }
    }
    "…".into()
}

// ---------------------------------------------------------------------------
// Fenêtre

fn popup(hwnd: HWND, entries: &[(u32, String, bool)]) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, label, checked) in entries {
            if *id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                continue;
            }
            let wl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
            let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, flags, *id as usize, windows::core::PCWSTR(wl.as_ptr()));
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0 as u32;
        let _ = DestroyMenu(m);
        cmd
    }
}

/// Clic droit sur une appli : ouvrir, l'épingler à côté de l'heure, la retirer.
fn app_menu(hwnd: HWND, id: &str) {
    let c = config::get();
    let (left, right) = (c.ilot_pilule_gauche.iter().any(|x| x == id), c.ilot_pilule_droite.iter().any(|x| x == id));
    let in_list = c.ilot_apps.iter().any(|x| x == id);
    let mut e = vec![
        (1, tr("Ouvrir", "Open").to_string(), false),
        (0, String::new(), false),
        (2, tr("Épingler à gauche de l'heure", "Pin left of the clock").to_string(), left),
        (3, tr("Épingler à droite de l'heure", "Pin right of the clock").to_string(), right),
    ];
    if in_list {
        e.push((0, String::new(), false));
        e.push((4, tr("Retirer de la liste des applis", "Remove from the app list").to_string(), false));
    }
    let id = id.to_string();
    match popup(hwnd, &e) {
        1 => launch_app(&id),
        2 => config::update(|c| {
            c.ilot_pilule_droite.retain(|x| *x != id);
            if left {
                c.ilot_pilule_gauche.retain(|x| *x != id);
            } else {
                c.ilot_pilule_gauche.push(id.clone());
            }
        }),
        3 => config::update(|c| {
            c.ilot_pilule_gauche.retain(|x| *x != id);
            if right {
                c.ilot_pilule_droite.retain(|x| *x != id);
            } else {
                c.ilot_pilule_droite.push(id.clone());
            }
        }),
        4 => config::update(|c| {
            c.ilot_apps.retain(|x| *x != id);
            c.ilot_pilule_gauche.retain(|x| *x != id);
            c.ilot_pilule_droite.retain(|x| *x != id);
        }),
        _ => {}
    }
}

/// Clic droit sur un fichier de l'étagère.
fn shelf_menu(hwnd: HWND, n: usize, path: &std::path::Path) {
    let e = vec![
        (1, tr("Ouvrir", "Open").to_string(), false),
        (2, tr("Afficher dans l'Explorateur", "Show in File Explorer").to_string(), false),
        (0, String::new(), false),
        (3, tr("Retirer de l'étagère", "Remove from the shelf").to_string(), false),
    ];
    match popup(hwnd, &e) {
        1 => stash::open(path),
        2 => stash::reveal(path),
        3 => {
            with(|i| i.remove_from_shelf(n));
        }
        _ => {}
    }
}

/// Bouton « + » de l'onglet Applis : un programme, ou un raccourci système.
fn add_menu(hwnd: HWND) {
    let c = config::get();
    let sys = ["sys:calc", "sys:taskmgr", "sys:desktop", "sys:explorer", "sys:terminal", "sys:settings"];
    let mut e = vec![(1, tr("Ajouter un programme…", "Add a program…").to_string(), false), (0, String::new(), false)];
    for (i, id) in sys.iter().enumerate() {
        let name = sys_app(id).map(|s| s.0).unwrap_or("");
        e.push((10 + i as u32, name.to_string(), c.ilot_apps.iter().any(|x| x == id)));
    }
    e.push((0, String::new(), false));
    e.push((2, tr("Remettre les applis par défaut", "Restore the default apps").to_string(), false));
    match popup(hwnd, &e) {
        1 => {
            let pick = stash::pick_file(hwnd, tr("Ajouter une appli", "Add an app"), tr("Programmes et raccourcis", "Programs and shortcuts"), "*.exe;*.lnk;*.url;*.bat;*.cmd");
            if let Some(p) = pick {
                config::update(|c| c.ilot_apps.push(p.display().to_string()));
            }
        }
        2 => config::update(|c| {
            for id in sys {
                if !c.ilot_apps.iter().any(|x| x == id) {
                    c.ilot_apps.push(id.to_string());
                }
            }
        }),
        n @ 10..=15 => {
            let id = sys[(n - 10) as usize].to_string();
            config::update(|c| {
                if c.ilot_apps.contains(&id) {
                    c.ilot_apps.retain(|x| *x != id);
                } else {
                    c.ilot_apps.push(id.clone());
                }
            });
        }
        _ => {}
    }
}

fn island_menu(hwnd: HWND) {
    // L'appli qui était devant avant le clic (l'îlot ne prend jamais le premier plan).
    let app = with(|i| i.last_app.clone()).unwrap_or_default();
    let quiet = !app.is_empty() && config::get().ilot_discret.contains(&app);
    let quiet_label = format!("{} {app}", tr("Se cacher pendant", "Hide while using"));
    let mut entries: Vec<(u32, String, bool)> = Vec::new();
    if !app.is_empty() {
        entries.push((3, quiet_label, quiet));
    }
    entries.push((1, tr("Réglages de l'îlot…", "Island settings…").into(), false));
    entries.push((2, tr("Masquer l'îlot", "Hide the island").into(), false));
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        for (id, label, checked) in &entries {
            let wl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
            let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, flags, *id as usize, windows::core::PCWSTR(wl.as_ptr()));
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0 as u32;
        let _ = DestroyMenu(m);
        match cmd {
            3 => {
                config::update(|c| {
                    if quiet {
                        c.ilot_discret.retain(|a| *a != app);
                    } else {
                        c.ilot_discret.push(app.clone());
                    }
                });
                reglages::refresh();
            }
            1 => reglages::open_tab(3),
            2 => {
                config::update(|c| c.ilot = false);
                // L'îlot se détruit hors de sa propre procédure.
                let _ = PostMessageW(hwnd, WM_ISLAND_CLOSE, WPARAM(0), LPARAM(0));
            }
            _ => {}
        }
    }
}

/// Transmet un clic sur une icône de notification à son appli.
fn clic_notif(n: usize, droit: bool) {
    if let Some(ic) = trayhost::icons().get(n) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        trayhost::click(ic, droit, false, p.x, p.y);
    }
}

fn pt(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let _p = pour(hwnd);
    let r = traiter(hwnd, msg, wp, lp);
    // Ces messages ont pu changer le minuteur ou l'étagère : les autres écrans suivent.
    let a_change = match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_DROPFILES => true,
        WM_TIMER => wp.0 == CLOCK_TIMER && with(|i| i.chef && i.timer.is_some()) == Some(true),
        _ => false,
    };
    if a_change {
        partager();
    }
    r
}

fn traiter(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER => {
                if wp.0 == ANIM_TIMER {
                    with(|i| i.tick());
                } else {
                    with(|i| i.slow_tick());
                }
                LRESULT(0)
            }
            WM_ISLAND_MEDIA => {
                chacun(|i| {
                    i.media = media::current();
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_ISLAND_CTRL => {
                with(|i| {
                    i.controls = extras::controls();
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                if extras::clip_changed(hwnd) {
                    chacun(|i| {
                        if config::get().ilot_bulle_copie {
                            i.clip_flash = Some(Instant::now());
                        }
                        i.start_anim();
                    });
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt(lp);
                // Glisser un fichier hors de l'étagère : vrai glisser-déposer Windows.
                let drag = with(|i| {
                    if let Some((Act::ShelfItem(n), sx, sy)) = i.press {
                        if (wp.0 & 1) != 0 && (x - sx).abs() + (y - sy).abs() > 6.0 {
                            i.press = None;
                            return i.shelf.get(n).cloned();
                        }
                    }
                    None
                })
                .flatten();
                if let Some(p) = drag {
                    stash::drag_out(hwnd, &[p]);
                    with(|i| {
                        i.prune_shelf();
                        i.start_anim();
                    });
                    return LRESULT(0);
                }
                with(|i| {
                    if !i.hover {
                        i.hover = true;
                        let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    i.left_at = None;
                    i.line = false;
                    if i.drag_vol {
                        i.set_vol_from(x);
                    }
                    if i.drag_bright {
                        i.set_bright_from(x);
                    }
                    i.hover_act = i.button_at(x, y);
                    i.start_anim();
                });
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                with(|i| {
                    i.hover = false;
                    i.hover_act = None;
                    i.left_at = Some(Instant::now());
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = pt(lp);
                if let Some(Act::Notif(n)) = with(|i| i.button_at(x, y)).flatten() {
                    clic_notif(n, false);
                    return LRESULT(0);
                }
                if with(|i| i.button_at(x, y) == Some(Act::AppAdd)).unwrap_or(false) {
                    with(|i| i.hold_open(30));
                    add_menu(hwnd);
                    with(|i| {
                        i.left_at = Some(Instant::now());
                        i.start_anim();
                    });
                    return LRESULT(0);
                }
                with(|i| {
                    let k = i.k;
                    if let Some(a) = i.button_at(x, y) {
                        if matches!(a, Act::ShelfItem(_)) {
                            i.press = Some((a, x, y));
                        } else {
                            i.perform(a);
                        }
                        return;
                    }
                    let near = |t: Option<R4>| t.is_some_and(|t| x >= t.0 - 8.0 * k && x < t.0 + t.2 + 8.0 * k && y >= t.1 && y < t.1 + t.3);
                    if near(i.vol_track) {
                        i.drag_vol = true;
                        SetCapture(hwnd);
                        i.set_vol_from(x);
                    } else if near(i.bright_track) {
                        i.drag_bright = true;
                        SetCapture(hwnd);
                        i.set_bright_from(x);
                    } else {
                        i.expanded = !i.expanded;
                        i.line = false;
                        if i.expanded {
                            i.vol = media::volume().unwrap_or(i.vol);
                            if i.page == 4 {
                                extras::controls_refresh(hwnd, WM_ISLAND_CTRL);
                            }
                        }
                    }
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = pt(lp);
                let open = with(|i| {
                    i.drag_vol = false;
                    i.drag_bright = false;
                    match i.press.take() {
                        Some((Act::ShelfItem(n), ..)) if i.button_at(x, y) == Some(Act::ShelfItem(n)) => i.shelf.get(n).cloned(),
                        _ => None,
                    }
                })
                .flatten();
                let _ = ReleaseCapture();
                if let Some(p) = open {
                    stash::open(&p);
                }
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                media::toggle_mute();
                with(|i| {
                    i.vol = media::volume().unwrap_or(i.vol);
                    i.vol_flash = Some(Instant::now());
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = pt(lp);
                if let Some(Act::Notif(n)) = with(|i| i.button_at(x, y)).flatten() {
                    clic_notif(n, true);
                    return LRESULT(0);
                }
                // Clic droit : un menu (plus de suppression d'un seul clic).
                let target = with(|i| {
                    let a = i.button_at(x, y);
                    let id = match a {
                        Some(Act::App(n)) => config::get().ilot_apps.get(n).cloned(),
                        Some(Act::PillApp(n)) => i.pill_apps.get(n).cloned(),
                        _ => None,
                    };
                    let path = match a {
                        Some(Act::ShelfItem(n)) => i.shelf.get(n).cloned(),
                        _ => None,
                    };
                    // Le panneau reste ouvert pendant le menu.
                    if i.expanded {
                        i.left_at = Some(Instant::now() + Duration::from_secs(30));
                    }
                    (a, id, path)
                });
                match target {
                    Some((Some(Act::App(_)) | Some(Act::PillApp(_)), Some(id), _)) => app_menu(hwnd, &id),
                    Some((Some(Act::ShelfItem(n)), _, Some(p))) => shelf_menu(hwnd, n, &p),
                    _ => island_menu(hwnd),
                }
                with(|i| {
                    if i.expanded {
                        i.left_at = Some(Instant::now());
                    }
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                if config::get().ilot_molette {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                    let (v, _) = media::volume().unwrap_or((0.5, false));
                    let nv = (v + delta * 0.02).clamp(0.0, 1.0);
                    media::set_volume(nv);
                    with(|i| {
                        i.vol = (nv, false);
                        i.vol_flash = Some(Instant::now());
                        i.start_anim();
                    });
                }
                LRESULT(0)
            }
            // Fichiers déposés sur l'îlot : ils vont sur l'étagère.
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut std::ffi::c_void);
                let n = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::new();
                for idx in 0..n {
                    let len = DragQueryFileW(hdrop, idx, None) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(hdrop, idx, Some(&mut buf));
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                }
                DragFinish(hdrop);
                let on_apps = with(|i| i.expanded && i.page == 5).unwrap_or(false);
                if on_apps {
                    // Onglet Applis ouvert : les fichiers déposés y sont épinglés.
                    config::update(|c| {
                        for p in &paths {
                            let s = p.display().to_string();
                            if !c.ilot_apps.contains(&s) {
                                c.ilot_apps.push(s);
                            }
                        }
                    });
                    with(|i| i.hold_open(2));
                } else if config::get().ilot_etagere {
                    with(|i| {
                        i.add_to_shelf(paths);
                        i.page = 2;
                        i.hold_open(2);
                    });
                }
                LRESULT(0)
            }
            WM_ISLAND_CLOSE => {
                shutdown();
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
                with(|i| {
                    i.relayout();
                    i.start_anim();
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
