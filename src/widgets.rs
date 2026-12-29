//! Widgets de bureau en verre dépoli : horloge (numérique ou analogique),
//! calendrier (avec les événements d'un agenda .ics), mémo à cocher et performances.
//!
//! Comme les enclos, ce sont des fenêtres posées sur le bureau, sous les autres
//! fenêtres. On les déplace en les tirant n'importe où, on les redimensionne par
//! les bords ; elles s'aimantent entre elles et aux enclos.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::agenda;
use crate::config::{self, Langue};
use crate::config::{Couleur, COULEURS};
use crate::enclos::{self, Entry};
use crate::i18n::{langue, tr};
use crate::render::{Canvas, Text};
use crate::{devant, extras, reglages, stash, Surface};

/// L'agenda a été relu : les calendriers se redessinent.
pub const WM_AGENDA: u32 = WM_APP + 30;
/// Commande venue des réglages : wparam = sorte de widget à créer (rang dans SORTES).
pub const WM_WIDGET_CMD: u32 = WM_APP + 32;
const WM_EDIT_DONE: u32 = WM_APP + 31;
const TICK: usize = 1;
/// Animation des icônes du widget de performances.
const ANIM: usize = 2;

type R4 = (f32, f32, f32, f32);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Horloge,
    Calendrier,
    Memo,
    Perf,
}

const SORTES: [Kind; 4] = [Kind::Horloge, Kind::Calendrier, Kind::Memo, Kind::Perf];

impl Kind {
    fn nom(self) -> &'static str {
        match self {
            Kind::Horloge => tr("Horloge", "Clock"),
            Kind::Calendrier => tr("Calendrier", "Calendar"),
            Kind::Memo => tr("Mémo", "Memo"),
            Kind::Perf => tr("Performances", "Performance"),
        }
    }
}

pub const CMD_COULEUR: usize = 100;

/// Entrées de menu pour créer un widget, numérotées à partir de `base`.
pub fn menu_sortes(base: u32) -> Vec<Entry<'static>> {
    SORTES.iter().enumerate().map(|(i, k)| Entry::Item(base + i as u32, k.nom(), false)).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Todo {
    pub texte: String,
    pub fait: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WidgetData {
    pub id: u64,
    pub kind: Kind,
    pub places: HashMap<String, [i32; 4]>,
    pub verrouille: bool,
    pub teinte: Couleur,
    pub analogique: bool,
    pub todos: Vec<Todo>,
}

impl Default for WidgetData {
    fn default() -> Self {
        Self { id: 0, kind: Kind::Horloge, places: HashMap::new(), verrouille: false, teinte: Couleur::Noir, analogique: false, todos: Vec::new() }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum WAct {
    PrevMonth,
    NextMonth,
    ThisMonth,
    Check(usize),
    Add,
    ClearDone,
}

struct Widget {
    data: WidgetData,
    hwnd: HWND,
    scale: f32,
    canvas: Canvas,
    surface: Surface,
    buttons: Vec<(R4, WAct)>,
    hover: Option<WAct>,
    /// Calendrier : mois affiché par rapport au mois actuel.
    month: i32,
    /// Mémo : défilement.
    scroll: f32,
    edit: HWND,
    /// Performances : une fenêtre maximisée le recouvre, inutile de l'animer.
    couvert: bool,
}

struct State {
    list: Vec<Widget>,
    text: Text,
    bold: Text,
    icons: Text,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

static MAIN: AtomicIsize = AtomicIsize::new(0);

fn main_hwnd() -> HWND {
    HWND(MAIN.load(Ordering::Relaxed) as *mut c_void)
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn with_w<R>(hwnd: HWND, f: impl FnOnce(&mut Widget) -> R) -> Option<R> {
    with(|st| st.list.iter_mut().find(|w| w.hwnd == hwnd).map(f)).flatten()
}

fn store_path() -> PathBuf {
    stash::app_dir().join("widgets.json")
}

fn save() {
    with(|st| {
        let v: Vec<WidgetData> = st.list.iter().map(|w| w.data.clone()).collect();
        let _ = std::fs::create_dir_all(stash::app_dir());
        if let Ok(t) = serde_json::to_string_pretty(&v) {
            let _ = std::fs::write(store_path(), t);
        }
    });
}

/// Écrit l'état actuel dans widgets.json (pour une sauvegarde).
pub fn enregistrer() {
    save();
}

/// Fenêtres des widgets (pour l'aimantation des enclos).
pub fn hwnds() -> Vec<HWND> {
    with(|st| st.list.iter().map(|w| w.hwnd).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Démarrage

pub fn init(main: HWND) {
    MAIN.store(main.0 as isize, Ordering::Relaxed);
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskWidget"),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
    let st = State {
        list: Vec::new(),
        text: Text::new(),
        bold: Text::with_fonts(&["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf"]),
        icons: Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]),
    };
    ST.with(|s| *s.borrow_mut() = Some(st));
    let list: Vec<WidgetData> = std::fs::read_to_string(store_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    for d in list {
        open_window(d);
    }
    agenda::refresh(false, main, WM_AGENDA);
}

pub fn shutdown() {
    save();
    with(|st| {
        for w in &st.list {
            unsafe {
                let _ = DestroyWindow(w.hwnd);
            }
        }
        st.list.clear();
    });
}

pub fn config_changed() {
    for h in hwnds() {
        let t = with_w(h, |w| w.data.teinte).unwrap_or(Couleur::Noir);
        unsafe {
            let c = config::get();
            enclos::apply_glass(h, t, c.widget_effet, c.widget_transparence);
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// L'agenda a changé : les calendriers se redessinent.
pub fn agenda_changed() {
    for h in hwnds() {
        unsafe {
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// Crée un widget (rang dans SORTES), à une place libre.
/// La couleur des widgets, s'ils ont tous la même (sans widget : celle du prochain).
pub fn couleur_commune() -> Option<Couleur> {
    let l: Vec<Couleur> = with(|st| st.list.iter().map(|w| w.data.teinte).collect()).unwrap_or_default();
    let c = l.first().copied().unwrap_or(config::get().widget_couleur);
    l.iter().all(|x| *x == c).then_some(c)
}

fn tout_colorer(c: Couleur) {
    config::update(|k| k.widget_couleur = c);
    with(|st| st.list.iter_mut().for_each(|w| w.data.teinte = c));
    save();
    config_changed();
    reglages::refresh();
}

/// Commande des réglages : créer un widget, ou `CMD_COULEUR` + rang pour tous les colorer.
pub fn command(cmd: usize) {
    match cmd.checked_sub(CMD_COULEUR).and_then(|i| COULEURS.get(i)) {
        Some(c) => tout_colorer(*c),
        None => create(cmd),
    }
}

pub fn create(kind: usize) {
    create_at(kind, None);
}

/// Crée un widget dans ce rectangle [x, y, largeur, hauteur] de l'écran.
pub fn create_at(kind: usize, place: Option<[i32; 4]>) {
    let kind = SORTES.get(kind).copied().unwrap_or(Kind::Horloge);
    let Some((id, n)) = with(|st| (st.list.iter().map(|w| w.data.id).max().unwrap_or(0) + 1, st.list.len() as i32)) else { return };
    let mut d = WidgetData { id, kind, teinte: config::get().widget_couleur, ..Default::default() };
    if kind == Kind::Memo {
        d.todos = vec![Todo { texte: tr("Clic sur + pour ajouter une tâche", "Click + to add a task").into(), fait: false }];
    }
    unsafe {
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let s = GetDpiForWindow(main_hwnd()).max(96) as f32 / 96.0;
        let (w, h) = match kind {
            Kind::Horloge => (280.0, 150.0),
            Kind::Calendrier => (310.0, 360.0),
            Kind::Memo => (270.0, 290.0),
            Kind::Perf => (320.0, 270.0),
        };
        let _ = n;
        let (pw, ph) = ((w * s) as i32, (h * s) as i32);
        let place = place.map(|r| [r[0], r[1], r[2].max((120.0 * s) as i32), r[3].max((80.0 * s) as i32)]).unwrap_or_else(|| {
            let (x, y) = free_spot(&work, pw, ph, (20.0 * s) as i32);
            [x, y, pw, ph]
        });
        d.places.insert(enclos::res_key(), place);
    }
    open_window(d);
    save();
}

/// Première place libre, en colonnes depuis le coin haut-droit de l'écran :
/// un nouveau widget ne recouvre ni un autre widget ni un enclos.
fn free_spot(work: &RECT, w: i32, h: i32, gap: i32) -> (i32, i32) {
    let mut taken: Vec<RECT> = Vec::new();
    for hw in hwnds().into_iter().chain(enclos_hwnds()) {
        let mut r = RECT::default();
        unsafe {
            if GetWindowRect(hw, &mut r).is_ok() && IsWindowVisible(hw).as_bool() {
                taken.push(r);
            }
        }
    }
    let overlaps = |x: i32, y: i32| taken.iter().any(|r| x < r.right + gap && x + w + gap > r.left && y < r.bottom + gap && y + h + gap > r.top);
    let mut x = work.right - w - gap * 2;
    while x > work.left {
        let mut y = work.top + gap * 3;
        while y + h < work.bottom {
            if !overlaps(x, y) {
                return (x, y);
            }
            y += gap;
        }
        x -= w / 2;
    }
    (work.right - w - gap * 2, work.top + gap * 3)
}

fn enclos_hwnds() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<HWND>);
        let mut cls = [0u16; 32];
        let n = GetClassNameW(h, &mut cls);
        if String::from_utf16_lossy(&cls[..n.max(0) as usize]) == "FerrisdeskEnclos" {
            out.push(h);
        }
        TRUE
    }
    unsafe {
        let _ = EnumThreadWindows(windows::Win32::System::Threading::GetCurrentThreadId(), Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

fn open_window(d: WidgetData) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let r = enclos::place_in(&d.places).unwrap_or([200, 200, 280, 150]);
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskWidget"), w!("Ferrisdesk"), WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN, r[0], r[1], r[2], r[3], HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        let kind = d.kind;
        let teinte = d.teinte;
        let w = Widget {
            data: d,
            hwnd,
            scale: GetDpiForWindow(hwnd).max(96) as f32 / 96.0,
            canvas: Canvas::new(1, 1),
            surface: Surface::new(1, 1),
            buttons: Vec::new(),
            hover: None,
            month: 0,
            scroll: 0.0,
            edit: HWND::default(),
            couvert: false,
        };
        with(|st| st.list.push(w));
        let c = config::get();
        enclos::apply_glass(hwnd, teinte, c.widget_effet, c.widget_transparence);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        devant::ranger(hwnd);
        match kind {
            Kind::Horloge => SetTimer(hwnd, TICK, 1000, None),
            Kind::Calendrier => SetTimer(hwnd, TICK, 60_000, None),
            Kind::Memo => 0,
            Kind::Perf => {
                crate::sysinfo::start_perf();
                SetTimer(hwnd, ANIM, 70, None);
                SetTimer(hwnd, TICK, 1000, None)
            }
        };
    }
}

fn locked(w: &Widget) -> bool {
    w.data.verrouille || config::get().enclos_verrou
}

// ---------------------------------------------------------------------------
// Dessin

const MOIS_FR: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
const MOIS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn month_name(m: u32) -> &'static str {
    let i = (m.clamp(1, 12) - 1) as usize;
    if langue() == Langue::Fr {
        MOIS_FR[i]
    } else {
        MOIS_EN[i]
    }
}

fn day_short(wd: u32) -> &'static str {
    let fr = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];
    let en = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    if langue() == Langue::Fr {
        fr[wd as usize % 7]
    } else {
        en[wd as usize % 7]
    }
}

struct Pen<'a> {
    c: &'a mut Canvas,
    text: &'a mut Text,
    bold: &'a mut Text,
    icons: &'a mut Text,
}

impl Pen<'_> {
    fn label(&mut self, bold: bool, x: f32, y: f32, s: &str, px: f32, rgb: [u8; 3], op: f32) {
        let all = |_: i32, _: i32| true;
        let t = if bold { &mut *self.bold } else { &mut *self.text };
        t.draw(self.c, x, y, s, px, rgb, op, &all);
    }

    fn measure(&mut self, bold: bool, s: &str, px: f32) -> f32 {
        if bold {
            self.bold.measure(s, px)
        } else {
            self.text.measure(s, px)
        }
    }

    fn glyph(&mut self, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], op: f32) {
        let s = ch.to_string();
        let w = self.icons.measure(&s, px);
        let asc = self.icons.ascent(px);
        let all = |_: i32, _: i32| true;
        self.icons.draw(self.c, cx - w / 2.0, cy - asc + px / 2.0, &s, px, rgb, op, &all);
    }

    fn fit(&mut self, s: &str, px: f32, max_w: f32) -> String {
        if self.text.measure(s, px) <= max_w {
            return s.to_string();
        }
        let mut chars: Vec<char> = s.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let c = format!("{}…", chars.iter().collect::<String>().trim_end());
            if self.text.measure(&c, px) <= max_w {
                return c;
            }
        }
        "…".into()
    }
}

impl Widget {
    fn paint(&mut self, text: &mut Text, bold: &mut Text, icons: &mut Text) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = (rc.right.max(1), rc.bottom.max(1));
        // (Sans fenêtre, dans les tests : la toile garde sa taille.)
        if !self.hwnd.is_invalid() && (self.canvas.w != w || self.canvas.h != h) {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
        let (w, h) = (self.canvas.w, self.canvas.h);
        let cfg = config::get();
        let tint = self.data.teinte.rgb();
        let fg = self.data.teinte.texte();
        let alpha = cfg.widget_effet.voile(cfg.widget_opacite) * config::reste(cfg.widget_transparence);
        let (wf, hf) = (w as f32, h as f32);
        self.canvas.px.fill(0);
        self.canvas.fill_round_rect(0.0, 0.0, wf, hf, 0.0, tint, alpha);
        let edge = [255, 255, 255];
        self.canvas.fill_round_rect(0.0, 0.0, wf, 1.0, 0.0, edge, 0.06);
        self.canvas.fill_round_rect(0.0, hf - 1.0, wf, 1.0, 0.0, edge, 0.04);
        self.canvas.fill_round_rect(0.0, 0.0, 1.0, hf, 0.0, edge, 0.05);
        self.canvas.fill_round_rect(wf - 1.0, 0.0, 1.0, hf, 0.0, edge, 0.05);
        if cfg.widget_effet == config::Effet::VerreTransparent && cfg.widget_transparence < 100 {
            self.canvas.reflets(self.scale);
        }
        self.buttons.clear();
        let kind = self.data.kind;
        let analog = self.data.analogique;
        let s = self.scale;
        let hover = self.hover;
        let month = self.month;
        let todos = self.data.todos.clone();
        let scroll = self.scroll;
        let accent = reglages::accent();
        let mut buttons = Vec::new();
        {
            let mut pen = Pen { c: &mut self.canvas, text, bold, icons };
            match kind {
                Kind::Horloge if analog => clock_analog(&mut pen, wf, hf, s, fg, accent),
                Kind::Horloge => clock_digital(&mut pen, wf, hf, s, fg),
                Kind::Calendrier => {
                    let astuce = tr("Clic droit : ajouter un agenda .ics", "Right-click: add an .ics calendar");
                    calendar(&mut pen, wf, hf, s, fg, accent, month, hover, &mut buttons, Some(astuce))
                },
                Kind::Perf => {
                    let mesures = crate::sysinfo::perf();
                    crate::perf::avancer(&mesures);
                    let tuiles = crate::perf::tuiles(&cfg.perf_mesures, &mesures);
                    // Plus petit que prévu : tout rétrécit ensemble.
                    let n = tuiles.len().max(1) as f32;
                    let k = s * ((hf - 20.0 * s) / (n * 42.0 * s)).min(wf / (190.0 * s)).clamp(0.5, 1.6);
                    let m = 12.0 * s;
                    crate::perf::rangees(pen.c, pen.text, pen.bold, &tuiles, (m, m * 0.8, wf - m * 2.0, hf - m * 1.6), k, fg, 1.0)
                }
                Kind::Memo => memo(&mut pen, wf, hf, s, fg, accent, &todos, scroll, hover, &mut buttons),
            }
        }
        self.buttons = buttons;
        let (w, h) = (self.canvas.w, self.canvas.h);
        unsafe {
            if self.surface.bits.is_null() || self.hwnd.is_invalid() {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let dc = GetDC(self.hwnd);
            let _ = BitBlt(dc, 0, 0, w, h, self.surface.dc, 0, 0, SRCCOPY);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn button_at(&self, x: f32, y: f32) -> Option<WAct> {
        self.buttons.iter().find(|(r, _)| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3).map(|(_, a)| *a)
    }
}

fn clock_digital(p: &mut Pen, w: f32, h: f32, _s: f32, fg: [u8; 3]) {
    let t = unsafe { GetLocalTime() };
    let secs = config::get().widget_secondes;
    let time = format!("{:02}:{:02}", t.wHour, t.wMinute);
    let big = (h * 0.46).min(w * 0.24);
    let small = big * 0.38;
    let tw = p.measure(true, &time, big);
    let sw = if secs { p.measure(true, &format!("{:02}", t.wSecond), small) + small * 0.35 } else { 0.0 };
    let x = (w - tw - sw) / 2.0;
    let y = h * 0.16;
    p.label(true, x, y, &time, big, fg, 0.97);
    if secs {
        p.label(true, x + tw + small * 0.35, y + big * 0.52, &format!("{:02}", t.wSecond), small, fg, 0.55);
    }
    let (today, _, _) = agenda::today();
    let wd = agenda::weekday(today);
    let date = if langue() == Langue::Fr {
        let days = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
        format!("{} {} {}", days[wd as usize], t.wDay, month_name(t.wMonth as u32))
    } else {
        let days = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        format!("{}, {} {}", days[wd as usize], month_name(t.wMonth as u32), t.wDay)
    };
    let fs = (big * 0.26).max(11.0);
    let dw = p.measure(false, &date, fs);
    p.label(false, (w - dw) / 2.0, y + big * 1.18, &date, fs, fg, 0.7);
}

fn clock_analog(p: &mut Pen, w: f32, h: f32, s: f32, fg: [u8; 3], accent: [u8; 3]) {
    let t = unsafe { GetLocalTime() };
    let r = (w.min(h) / 2.0 - 14.0 * s).max(10.0);
    let (cx, cy) = (w / 2.0, h / 2.0);
    // Cadran : 12 traits, plus marqués toutes les 3 heures.
    for i in 0..12 {
        let a = i as f32 / 12.0 * std::f32::consts::TAU;
        let (sa, ca) = (a.sin(), -a.cos());
        let major = i % 3 == 0;
        let inner = r * if major { 0.80 } else { 0.87 };
        p.c.line(cx + sa * inner, cy + ca * inner, cx + sa * r * 0.95, cy + ca * r * 0.95, if major { 2.6 } else { 1.4 } * s, fg, if major { 0.9 } else { 0.5 });
    }
    let sec = t.wSecond as f32;
    let min = t.wMinute as f32 + sec / 60.0;
    let hour = (t.wHour % 12) as f32 + min / 60.0;
    let hand = |frac: f32, len: f32| {
        let a = frac * std::f32::consts::TAU;
        (cx + a.sin() * len, cy - a.cos() * len)
    };
    let (hx, hy) = hand(hour / 12.0, r * 0.5);
    p.c.line(cx, cy, hx, hy, 4.2 * s, fg, 0.95);
    let (mx, my) = hand(min / 60.0, r * 0.74);
    p.c.line(cx, cy, mx, my, 2.8 * s, fg, 0.95);
    if config::get().widget_secondes {
        let (sx, sy) = hand(sec / 60.0, r * 0.82);
        p.c.line(cx, cy, sx, sy, 1.3 * s, accent, 1.0);
    }
    p.c.fill_round_rect(cx - 3.5 * s, cy - 3.5 * s, 7.0 * s, 7.0 * s, 3.5 * s, accent, 1.0);
}

#[allow(clippy::too_many_arguments)]
fn calendar(p: &mut Pen, w: f32, h: f32, s: f32, fg: [u8; 3], accent: [u8; 3], month: i32, hover: Option<WAct>, buttons: &mut Vec<(R4, WAct)>, astuce: Option<&str>) {
    let pad = 14.0 * s;
    let t = unsafe { GetLocalTime() };
    let (today, _, _) = agenda::today();
    let total = t.wYear as i32 * 12 + t.wMonth as i32 - 1 + month;
    let (y, m) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
    // En-tête : mois et flèches.
    let title = format!("{} {}", month_name(m), y);
    let title = if langue() == Langue::Fr { capitalize(&title) } else { title };
    p.label(true, pad, pad - 2.0 * s, &title, 15.0 * s, fg, 0.97);
    let tw = p.measure(true, &title, 15.0 * s);
    buttons.push(((pad, pad - 4.0 * s, tw, 22.0 * s), WAct::ThisMonth));
    for (i, (act, ic)) in [(WAct::PrevMonth, '\u{E76B}'), (WAct::NextMonth, '\u{E76C}')].into_iter().enumerate() {
        let b = 26.0 * s;
        let r = (w - pad - b * (2 - i) as f32 - 4.0 * s * (1 - i) as f32, pad - 5.0 * s, b, b);
        if hover == Some(act) {
            p.c.fill_round_rect(r.0, r.1, r.2, r.3, 6.0 * s, fg, 0.15);
        }
        p.glyph(ic, r.0 + b / 2.0, r.1 + b / 2.0, 11.0 * s, fg, 0.8);
        buttons.push((r, act));
    }
    // Jours de la semaine (le lundi d'abord).
    let heads: [&str; 7] = if langue() == Langue::Fr { ["L", "M", "M", "J", "V", "S", "D"] } else { ["M", "T", "W", "T", "F", "S", "S"] };
    let cw = (w - pad * 2.0) / 7.0;
    let hy = pad + 30.0 * s;
    for (i, d) in heads.iter().enumerate() {
        let dw = p.measure(false, d, 11.0 * s);
        p.label(false, pad + cw * i as f32 + (cw - dw) / 2.0, hy, d, 11.0 * s, fg, 0.5);
    }
    // Grille : 6 semaines.
    let first = agenda::days_from_civil(y, m, 1);
    let start = first - agenda::weekday(first) as i64;
    // Sans `astuce`, la liste des événements n'est pas dessinée : la grille prend la place.
    let events_h = if astuce.is_some() { (h * 0.30).max(40.0 * s) } else { 0.0 };
    let gy = hy + 20.0 * s;
    let rh = ((h - gy - events_h - pad) / 6.0).max(14.0 * s).min(cw * 0.9);
    let evs = agenda::events(start, start + 42);
    for i in 0..42 {
        let day = start + i;
        let (_, dm, dd) = agenda::civil_from_days(day);
        let (col, row) = ((i % 7) as f32, (i / 7) as f32);
        let cx = pad + cw * col + cw / 2.0;
        let cy = gy + rh * row + rh / 2.0;
        let num = dd.to_string();
        let fs = 12.0 * s;
        let nw = p.measure(false, &num, fs);
        let asc = p.text.ascent(fs);
        let is_today = day == today;
        if is_today {
            let r = (rh * 0.46).min(cw * 0.46);
            p.c.fill_round_rect(cx - r, cy - r, r * 2.0, r * 2.0, r, accent, 1.0);
        }
        let op = if dm != m { 0.3 } else { 0.92 };
        p.label(is_today, cx - nw / 2.0, cy - asc * 0.62, &num, fs, if is_today { [255, 255, 255] } else { fg }, op);
        if !is_today && evs.iter().any(|e| e.day == day) {
            p.c.fill_round_rect(cx - 1.8 * s, cy + rh * 0.30, 3.6 * s, 3.6 * s, 1.8 * s, accent, op);
        }
    }
    let Some(astuce) = astuce else { return };
    // Prochains événements.
    let ey = gy + rh * 6.0 + 8.0 * s;
    p.c.fill_round_rect(pad, ey - 4.0 * s, w - pad * 2.0, 1.0, 0.0, fg, 0.12);
    let upcoming: Vec<agenda::Event> = agenda::events(today, today + 45).into_iter().take(12).collect();
    let line_h = 19.0 * s;
    let max_lines = (((h - ey - pad * 0.5) / line_h).floor() as usize).max(0);
    if upcoming.is_empty() {
        let msg = if config::get().agenda_source.is_empty() {
            astuce
        } else {
            tr("Rien de prévu.", "Nothing planned.")
        };
        if max_lines > 0 {
            p.label(false, pad, ey + 2.0 * s, msg, 11.5 * s, fg, 0.55);
        }
        return;
    }
    for (i, e) in upcoming.iter().take(max_lines).enumerate() {
        let ly = ey + i as f32 * line_h;
        let (_, _, dd) = agenda::civil_from_days(e.day);
        let when = if e.day == today { tr("Auj.", "Today").to_string() } else { format!("{} {}", day_short(agenda::weekday(e.day)), dd) };
        let time = e.time.map(|(hh, mm)| format!("{hh:02}:{mm:02}")).unwrap_or_default();
        p.c.fill_round_rect(pad, ly + 5.0 * s, 3.0 * s, 10.0 * s, 1.5 * s, accent, 0.9);
        p.label(true, pad + 9.0 * s, ly + 1.0 * s, &when, 11.0 * s, fg, 0.85);
        p.label(false, pad + 62.0 * s, ly + 1.0 * s, &time, 11.0 * s, fg, 0.6);
        let tx = pad + if time.is_empty() { 62.0 } else { 100.0 } * s;
        let title = p.fit(&e.title, 11.5 * s, w - pad - tx);
        p.label(false, tx, ly + 1.0 * s, &title, 11.5 * s, fg, 0.95);
    }
}

/// Le calendrier du widget, dessiné sur une toile à part (panneau du dock).
/// Renvoie les zones cliquables : -1 / +1 = changer de mois, 0 = mois actuel.
#[allow(clippy::too_many_arguments)]
pub fn dessiner_calendrier(c: &mut Canvas, text: &mut Text, bold: &mut Text, icons: &mut Text, s: f32, fg: [u8; 3], evenements: bool, mois: i32, survol: Option<i32>) -> Vec<(R4, i32)> {
    let (w, h) = (c.w as f32, c.h as f32);
    let hover = survol.map(|m| match m {
        -1 => WAct::PrevMonth,
        1 => WAct::NextMonth,
        _ => WAct::ThisMonth,
    });
    let mut zones = Vec::new();
    let mut pen = Pen { c, text, bold, icons };
    let astuce = tr("Aucun agenda (voir Réglages → Widgets)", "No calendar (see Settings → Widgets)");
    calendar(&mut pen, w, h, s, fg, reglages::accent(), mois, hover, &mut zones, evenements.then_some(astuce));
    let sens = |a| match a {
        WAct::PrevMonth => -1,
        WAct::NextMonth => 1,
        _ => 0,
    };
    zones.into_iter().map(|(r, a)| (r, sens(a))).collect()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn memo(p: &mut Pen, w: f32, h: f32, s: f32, fg: [u8; 3], accent: [u8; 3], todos: &[Todo], scroll: f32, hover: Option<WAct>, buttons: &mut Vec<(R4, WAct)>) {
    let pad = 14.0 * s;
    let left = todos.iter().filter(|t| !t.fait).count();
    p.label(true, pad, pad - 2.0 * s, tr("Mémo", "Memo"), 15.0 * s, fg, 0.97);
    let tw = p.measure(true, tr("Mémo", "Memo"), 15.0 * s);
    if left > 0 {
        p.label(false, pad + tw + 8.0 * s, pad + 1.0 * s, &left.to_string(), 12.0 * s, fg, 0.5);
    }
    let b = 26.0 * s;
    let add = (w - pad - b, pad - 5.0 * s, b, b);
    if hover == Some(WAct::Add) {
        p.c.fill_round_rect(add.0, add.1, add.2, add.3, 6.0 * s, fg, 0.15);
    }
    p.glyph('\u{E710}', add.0 + b / 2.0, add.1 + b / 2.0, 12.0 * s, fg, 0.85);
    buttons.push((add, WAct::Add));

    let top = pad + 32.0 * s;
    let row = 28.0 * s;
    let done = todos.iter().any(|t| t.fait);
    let bottom = h - pad - if done { 22.0 * s } else { 0.0 };
    for (i, t) in todos.iter().enumerate() {
        let y = top + i as f32 * row - scroll;
        if y + row < top || y > bottom - row * 0.5 {
            continue;
        }
        let r = (pad - 4.0 * s, y, w - pad * 2.0 + 8.0 * s, row - 2.0 * s);
        if hover == Some(WAct::Check(i)) {
            p.c.fill_round_rect(r.0, r.1, r.2, r.3, 7.0 * s, fg, 0.10);
        }
        // Case ronde à cocher.
        let (bx, by, br) = (pad + 8.0 * s, y + row / 2.0 - 1.0 * s, 8.0 * s);
        if t.fait {
            p.c.fill_round_rect(bx - br, by - br, br * 2.0, br * 2.0, br, accent, 1.0);
            p.glyph('\u{E73E}', bx, by, 9.0 * s, [255, 255, 255], 1.0);
        } else {
            p.c.fill_round_rect(bx - br, by - br, br * 2.0, br * 2.0, br, fg, 0.55);
            p.c.fill_round_rect(bx - br + 1.6 * s, by - br + 1.6 * s, (br - 1.6 * s) * 2.0, (br - 1.6 * s) * 2.0, br - 1.6 * s, [20, 20, 24], 0.55);
        }
        let tx = pad + 24.0 * s;
        let txt = p.fit(&t.texte, 12.5 * s, w - tx - pad);
        let asc = p.text.ascent(12.5 * s);
        let ty = y + row / 2.0 - asc * 0.62 - 1.0 * s;
        p.label(false, tx, ty, &txt, 12.5 * s, fg, if t.fait { 0.4 } else { 0.95 });
        if t.fait {
            let tw = p.measure(false, &txt, 12.5 * s);
            p.c.fill_round_rect(tx, by, tw, 1.2 * s, 0.0, fg, 0.45);
        }
        buttons.push((r, WAct::Check(i)));
    }
    if done {
        let l = tr("Effacer les terminées", "Clear completed");
        let lw = p.measure(false, l, 11.5 * s);
        let r = (w - pad - lw - 12.0 * s, h - pad - 18.0 * s, lw + 12.0 * s, 20.0 * s);
        if hover == Some(WAct::ClearDone) {
            p.c.fill_round_rect(r.0, r.1, r.2, r.3, 6.0 * s, fg, 0.12);
        }
        p.label(false, r.0 + 6.0 * s, r.1 + 2.0 * s, l, 11.5 * s, fg, 0.6);
        buttons.push((r, WAct::ClearDone));
    }
}

// ---------------------------------------------------------------------------
// Actions

fn act(hwnd: HWND, a: WAct) {
    match a {
        WAct::PrevMonth => {
            with_w(hwnd, |w| w.month -= 1);
        }
        WAct::NextMonth => {
            with_w(hwnd, |w| w.month += 1);
        }
        WAct::ThisMonth => {
            with_w(hwnd, |w| w.month = 0);
        }
        WAct::Check(i) => {
            with_w(hwnd, |w| {
                if let Some(t) = w.data.todos.get_mut(i) {
                    t.fait = !t.fait;
                }
            });
            save();
        }
        WAct::ClearDone => {
            with_w(hwnd, |w| w.data.todos.retain(|t| !t.fait));
            save();
        }
        WAct::Add => start_edit(hwnd),
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn start_edit(hwnd: HWND) {
    let Some(s) = with_w(hwnd, |w| w.scale) else { return };
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let pad = (12.0 * s) as i32;
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32);
        let hh = (26.0 * s) as i32;
        let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, pad, rc.bottom - pad - hh, rc.right - pad * 2, hh, hwnd, HMENU::default(), hinst, None) else {
            return;
        };
        let font = CreateFontW((-13.0 * s) as i32, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET.0 as u32, 0, 0, CLEARTYPE_QUALITY.0 as u32, 0, w!("Segoe UI"));
        SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        let cue: Vec<u16> = tr("Nouvelle tâche, puis Entrée", "New task, then Enter").encode_utf16().chain(std::iter::once(0)).collect();
        const EM_SETCUEBANNER: u32 = 0x1501;
        SendMessageW(edit, EM_SETCUEBANNER, WPARAM(1), LPARAM(cue.as_ptr() as isize));
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        with_w(hwnd, |w| w.edit = edit);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(edit);
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let parent = GetParent(hwnd).unwrap_or_default();
    match msg {
        WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => {
            let _ = PostMessageW(parent, WM_EDIT_DONE, WPARAM(1), LPARAM(0));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            let _ = PostMessageW(parent, WM_EDIT_DONE, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_CHAR if wp.0 == 13 || wp.0 == 27 => LRESULT(0),
        WM_KILLFOCUS => {
            let _ = PostMessageW(parent, WM_EDIT_DONE, WPARAM(1), LPARAM(0));
            DefSubclassProc(hwnd, msg, wp, lp)
        }
        _ => DefSubclassProc(hwnd, msg, wp, lp),
    }
}

fn finish_edit(hwnd: HWND, keep: bool) {
    let Some(edit) = with_w(hwnd, |w| std::mem::take(&mut w.edit)) else { return };
    if edit.is_invalid() {
        return;
    }
    unsafe {
        if keep {
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(edit, &mut buf);
            let t = String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string();
            if !t.is_empty() {
                with_w(hwnd, |w| w.data.todos.push(Todo { texte: t, fait: false }));
                save();
            }
        }
        let _ = RemoveWindowSubclass(edit, Some(edit_proc), 1);
        let _ = DestroyWindow(edit);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn menu(hwnd: HWND, item: Option<usize>) {
    let Some(d) = with_w(hwnd, |w| w.data.clone()) else { return };
    let teintes: Vec<Entry> = COULEURS.iter().enumerate().map(|(i, t)| Entry::Item(100 + i as u32, t.nom(), *t == d.teinte)).collect();
    let mut e: Vec<Entry> = Vec::new();
    if let Some(i) = item {
        if d.kind == Kind::Memo && i < d.todos.len() {
            e.push(Entry::Item(20, tr("Supprimer cette tâche", "Delete this task"), false));
            e.push(Entry::Sep);
        }
    }
    match d.kind {
        Kind::Horloge => e.push(Entry::Item(1, tr("Horloge analogique", "Analog clock"), d.analogique)),
        Kind::Calendrier => {
            e.push(Entry::Item(2, tr("Utiliser le lien .ics copié", "Use the copied .ics link"), false));
            e.push(Entry::Item(3, tr("Choisir un fichier .ics…", "Choose an .ics file…"), false));
            if !config::get().agenda_source.is_empty() {
                e.push(Entry::Item(4, tr("Actualiser l'agenda", "Refresh the calendar"), false));
                e.push(Entry::Item(5, tr("Retirer l'agenda", "Remove the calendar"), false));
            }
        }
        Kind::Memo => {
            e.push(Entry::Item(6, tr("Ajouter une tâche", "Add a task"), false));
            e.push(Entry::Item(7, tr("Effacer les terminées", "Clear completed"), false));
        }
        Kind::Perf => e.push(Entry::Sub(tr("Mesures affichées", "Shown readings"), crate::perf::menu(50))),
    }
    e.push(Entry::Sep);
    e.push(Entry::Sub(tr("Couleur", "Color"), teintes));
    e.push(Entry::Item(8, tr("Verrouiller", "Lock"), d.verrouille));
    e.push(Entry::Sep);
    e.push(Entry::Sub(
        tr("Nouveau widget", "New widget"),
        menu_sortes(30),
    ));
    e.push(Entry::Item(9, tr("Réglages des widgets…", "Widget settings…"), false));
    e.push(Entry::Sep);
    e.push(Entry::Item(10, tr("Supprimer le widget", "Delete the widget"), false));
    let cmd = enclos::show_menu(hwnd, &e);
    let main = main_hwnd();
    match cmd {
        1 => {
            with_w(hwnd, |w| w.data.analogique = !w.data.analogique);
            save();
        }
        2 => {
            let link = extras::clipboard_text(hwnd).unwrap_or_default();
            let ok = ["http://", "https://", "webcal://"].iter().any(|p| link.starts_with(p));
            if ok {
                config::update(|c| c.agenda_source = link);
                agenda::refresh(true, main, WM_AGENDA);
            } else {
                let m: Vec<u16> = tr(
                    "Copie d'abord le lien de ton agenda (adresse secrète iCal de Google Agenda, lien .ics d'Outlook...), puis réessaie.",
                    "First copy your calendar link (Google Calendar secret iCal address, Outlook .ics link...), then try again.",
                )
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
                unsafe {
                    MessageBoxW(hwnd, PCWSTR(m.as_ptr()), w!("Ferrisdesk"), MB_OK | MB_ICONINFORMATION);
                }
            }
        }
        3 => {
            if let Some(p) = stash::pick_file(hwnd, tr("Agenda .ics", ".ics calendar"), tr("Agenda (*.ics)", "Calendar (*.ics)"), "*.ics") {
                config::update(|c| c.agenda_source = p.display().to_string());
                agenda::refresh(true, main, WM_AGENDA);
            }
        }
        4 => agenda::refresh(true, main, WM_AGENDA),
        5 => {
            config::update(|c| c.agenda_source.clear());
            agenda::clear();
        }
        6 => start_edit(hwnd),
        7 => {
            with_w(hwnd, |w| w.data.todos.retain(|t| !t.fait));
            save();
        }
        8 => {
            with_w(hwnd, |w| w.data.verrouille = !w.data.verrouille);
            save();
        }
        9 => reglages::open_tab(reglages::onglet::WIDGETS),
        10 => {
            with(|st| st.list.retain(|w| w.hwnd != hwnd));
            save();
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        20 => {
            if let Some(i) = item {
                with_w(hwnd, |w| {
                    if i < w.data.todos.len() {
                        w.data.todos.remove(i);
                    }
                });
                save();
            }
        }
        30..=39 => create((cmd - 30) as usize),
        50..=59 => {
            if let Some(m) = crate::perf::MESURES.get((cmd - 50) as usize) {
                config::update(|c| crate::perf::basculer(&mut c.perf_mesures, *m));
                crate::dock::recomposer();
                reglages::refresh();
            }
        }
        100..=199 => {
            if let Some(t) = COULEURS.get((cmd - 100) as usize) {
                with_w(hwnd, |w| w.data.teinte = *t);
                save();
                unsafe { enclos::apply_glass(hwnd, *t, config::get().widget_effet, config::get().widget_transparence) };
            }
        }
        _ => {}
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn remember_place(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        with_w(hwnd, |w| {
            w.data.places.insert(enclos::res_key(), [r.left, r.top, r.right - r.left, r.bottom - r.top]);
        });
    }
    save();
    enclos::reclip();
}

// ---------------------------------------------------------------------------
// Fenêtre

fn client_pt(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_NCHITTEST => {
                let (sx, sy) = client_pt(lp);
                let mut pt = POINT { x: sx as i32, y: sy as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                let Some((scale, is_locked, on_button, editing)) = with_w(hwnd, |w| (w.scale, locked(w), w.button_at(pt.x as f32, pt.y as f32).is_some(), !w.edit.is_invalid())) else {
                    return LRESULT(HTCLIENT as isize);
                };
                if on_button || editing || is_locked {
                    return LRESULT(HTCLIENT as isize);
                }
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let b = (7.0 * scale) as i32;
                let (l, r, t, bt) = (pt.x < b, pt.x >= rc.right - b, pt.y < b, pt.y >= rc.bottom - b);
                let ht = match (l, r, t, bt) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT,
                    (_, true, ..) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    // Partout ailleurs : on tire le widget pour le déplacer.
                    _ => HTCAPTION,
                };
                LRESULT(ht as isize)
            }
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)),
            WM_NCPAINT => LRESULT(0),
            WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTCAPTION => {
                // Double-clic sur l'horloge : numérique ↔ analogique.
                let is_clock = with_w(hwnd, |w| {
                    if w.data.kind == Kind::Horloge {
                        w.data.analogique = !w.data.analogique;
                        true
                    } else {
                        false
                    }
                });
                if is_clock == Some(true) {
                    save();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_NCRBUTTONUP if wp.0 as u32 == HTCAPTION => {
                menu(hwnd, None);
                LRESULT(0)
            }
            WM_CONTEXTMENU => LRESULT(0),
            WM_SYSCOMMAND => {
                let c = (wp.0 & 0xFFF0) as u32;
                if c == SC_MAXIMIZE || c == SC_MINIMIZE || c == SC_RESTORE || c == SC_KEYMENU {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_GETMINMAXINFO => {
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                mm.ptMinTrackSize = POINT { x: (120.0 * s) as i32, y: (80.0 * s) as i32 };
                LRESULT(0)
            }
            WM_MOVING => {
                enclos::snap_move(hwnd, &mut *(lp.0 as *mut RECT));
                LRESULT(1)
            }
            WM_SIZING => {
                enclos::snap_size(hwnd, wp.0 as u32, &mut *(lp.0 as *mut RECT));
                LRESULT(1)
            }
            WM_EXITSIZEMOVE => {
                remember_place(hwnd);
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGING => {
                devant::garder_au_fond(lp);
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGED => {
                crate::verre::suivre(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DESTROY => {
                crate::verre::retirer(hwnd);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => {
                let editing = with_w(hwnd, |w| !w.edit.is_invalid()).unwrap_or(false);
                LRESULT(if editing { MA_ACTIVATE } else { MA_NOACTIVATE } as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(|st| {
                    let State { list, text, bold, icons } = st;
                    if let Some(w) = list.iter_mut().find(|w| w.hwnd == hwnd) {
                        w.paint(text, bold, icons);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == ANIM => {
                if with_w(hwnd, |w| w.couvert) == Some(false) {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TICK => {
                if with_w(hwnd, |w| w.data.kind == Kind::Perf) == Some(true) {
                    let couvert = crate::dock::fenetre_maximisee(crate::ecrans::de_fenetre(hwnd));
                    with_w(hwnd, |w| w.couvert = couvert);
                }
                let is_cal = with_w(hwnd, |w| w.data.kind == Kind::Calendrier).unwrap_or(false);
                if is_cal {
                    agenda::refresh(false, main_hwnd(), WM_AGENDA);
                }
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                with_w(hwnd, |w| w.scale = (wp.0 & 0xFFFF) as f32 / 96.0);
                let _ = SetWindowPos(hwnd, HWND::default(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = client_pt(lp);
                let changed = with_w(hwnd, |w| {
                    let h = w.button_at(x, y);
                    let c = h != w.hover;
                    w.hover = h;
                    c
                });
                if changed == Some(true) {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                with_w(hwnd, |w| w.hover = None);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = client_pt(lp);
                if let Some(a) = with_w(hwnd, |w| w.button_at(x, y)).flatten() {
                    act(hwnd, a);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = client_pt(lp);
                let item = with_w(hwnd, |w| match w.button_at(x, y) {
                    Some(WAct::Check(i)) => Some(i),
                    _ => None,
                })
                .flatten();
                menu(hwnd, item);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                with_w(hwnd, |w| match w.data.kind {
                    Kind::Calendrier => w.month -= delta.signum() as i32,
                    Kind::Memo => {
                        let max = (w.data.todos.len() as f32 * 28.0 * w.scale - (w.canvas.h as f32 - 90.0 * w.scale)).max(0.0);
                        w.scroll = (w.scroll - delta * 28.0 * w.scale).clamp(0.0, max);
                    }
                    Kind::Horloge | Kind::Perf => {}
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_EDIT_DONE => {
                finish_edit(hwnd, wp.0 == 1);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut c_void);
                SetTextColor(hdc, COLORREF(0x00F0_F0F0));
                SetBkColor(hdc, COLORREF(0x0024_2424));
                static BRUSH: AtomicIsize = AtomicIsize::new(0);
                let mut b = BRUSH.load(Ordering::Relaxed);
                if b == 0 {
                    b = CreateSolidBrush(COLORREF(0x0024_2424)).0 as isize;
                    BRUSH.store(b, Ordering::Relaxed);
                }
                LRESULT(b)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Un widget dessiné hors écran (image du README) : les performances données, ou l'horloge.
#[cfg(test)]
pub(crate) fn vitrine(perf: Option<crate::sysinfo::Perf>, w: i32, h: i32, echelle: f32) -> Canvas {
    let mut wid = Widget {
        data: WidgetData { kind: if perf.is_some() { Kind::Perf } else { Kind::Horloge }, ..Default::default() },
        hwnd: HWND::default(),
        scale: echelle,
        canvas: Canvas::new(w, h),
        surface: unsafe { Surface::new(1, 1) },
        buttons: Vec::new(),
        hover: None,
        month: 0,
        scroll: 0.0,
        edit: HWND::default(),
        couvert: false,
    };
    if let Some(p) = perf {
        crate::sysinfo::simuler(p);
    }
    let bold = || Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]);
    wid.paint(&mut Text::new(), &mut bold(), &mut Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]));
    wid.canvas
}
