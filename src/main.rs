//! Ferrisdesk — replie le coin supérieur droit du bureau pour y ranger des fichiers.
//!
//! Compatible avec la plupart des fonds d'écran animés : la fenêtre ne s'attache pas à la couche du
//! fond d'écran (WorkerW). C'est une fenêtre transparente placée juste
//! au-dessus du bureau, et le dos du rabat affiche le fond d'écran animé en
//! direct grâce à Windows.Graphics.Capture.

#![windows_subsystem = "windows"]

mod bulles;
mod bureau;
mod calcul;
mod capture;
mod capteurs;
mod action_notif;
mod agenda;
mod apercu;
mod appmenu;
mod arbre;
mod appid;
mod applis;
mod clavier;
mod config;
mod copies;
mod corbeille;
mod demarrer;
mod demarrer_epingler;
mod devant;
mod dessins;
mod dock;
mod ecrans;
mod extras;
mod enclos;
mod gardien;
mod i18n;
mod glisser;
mod ilot;
mod journal;
mod lanceur;
mod logiciels;
mod magasin;
mod media;
mod menu;
mod menu_shell;
mod mosaique;
mod notifs;
mod ouvrir_avec;
mod panneau;
mod pastilles;
mod perf;
mod pile;
mod places;
mod raccourcis;
mod recherche;
mod reglages;
mod render;
mod reprise;
mod sauvegarde;
mod stash;
mod sysinfo;
mod temoin;
mod titre;
mod trayhost;
mod traits;
mod uac;
mod verre;
mod bureaux;
mod bureaux_vue;
mod update;
#[cfg(test)]
mod vitrine;
mod widgets;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Ole::{OleInitialize, DROPEFFECT, DROPEFFECT_MOVE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use config::{CouleurReserve, DosRabat};
use enclos::Entry;
use raccourcis::Action;
use i18n::tr;
use render::{Canvas, Text};

const WM_TRAY: u32 = WM_APP + 1;
/// Envoyé par une 2e copie de Ferrisdesk lancée : on ouvre les réglages.
const WM_OPEN_SETTINGS: u32 = WM_APP + 3;
/// Premier lancement : la fenêtre d'accueil.
const WM_ACCUEIL: u32 = WM_APP + 9;
const TIMER_ID: usize = 1;
/// Minuterie lente : relit les dossiers des enclos, range le bureau.
const POLL_TIMER: usize = 2;
/// Recherche de mise à jour : 20 s après le démarrage, puis toutes les 6 heures.
const MAJ_TIMER: usize = 3;
/// Le rabat est au-dessus des fenêtres : une appli est-elle passée en plein écran ?
const PLEIN_TIMER: usize = 4;
const CELL: f32 = 80.0; // taille d'une case d'élément (px à 100 %)
const PAD: f32 = 14.0;

/// Coin choisi : à gauche (sinon à droite), en bas (sinon en haut).
fn flips() -> (bool, bool) {
    let c = config::get().coin;
    (c.left(), c.bottom())
}

/// Ouvert par un raccourci, le rabat passe devant les fenêtres jusqu'à ce qu'il se referme.
static RABAT_DEVANT: AtomicBool = AtomicBool::new(false);
/// Une appli est en plein écran : le rabat s'efface.
static RABAT_CACHE: AtomicBool = AtomicBool::new(false);

fn topmost() -> bool {
    config::get().au_dessus || RABAT_DEVANT.load(Ordering::Relaxed)
}

/// Couleur du fond de la réserve selon les réglages.
fn reserve_color() -> [f32; 3] {
    match config::get().couleur_reserve {
        CouleurReserve::Sombre => [20.0, 21.0, 27.0],
        CouleurReserve::Graphite => [46.0, 46.0, 50.0],
        CouleurReserve::BleuNuit => [14.0, 22.0, 46.0],
        CouleurReserve::Accent => {
            let a = reglages::accent();
            [a[0] as f32 * 0.35, a[1] as f32 * 0.35, a[2] as f32 * 0.35]
        }
    }
}

fn paper_back() -> bool {
    config::get().dos_rabat == DosRabat::Papier
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Exécute `f` sur l'état de l'app. Si l'état est déjà emprunté (boucle
/// modale d'un menu ou d'une copie de fichiers), le message est ignoré.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

enum Drag {
    None,
    Corner { start: (i32, i32), moved: bool },
    Item { idx: usize, start: (i32, i32) },
}

/// Surface GDI (DIB 32 bits) passée à UpdateLayeredWindow.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}

impl Surface {
    unsafe fn new(w: i32, h: i32) -> Self {
        let screen = GetDC(HWND::default());
        let dc = CreateCompatibleDC(screen);
        ReleaseDC(HWND::default(), screen);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0).unwrap_or_default();
        let old = SelectObject(dc, bmp);
        Self { dc, bmp, old, bits: bits as *mut u32 }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

struct App {
    hwnd: HWND,
    scale: f32,
    size: i32,
    pos: (i32, i32),
    monitor: HMONITOR,
    cap_origin: (i32, i32),

    closed_d: f32,
    hover_d: f32,
    open_d: f32,
    max_d: f32,
    d: f32,
    target: f32,
    open: bool,
    hovering: bool,
    drag: Drag,

    items: Vec<stash::Item>,
    /// Case de chaque élément de `items` (None : plus de place), et leur mémoire sur le disque.
    cases: Vec<Option<usize>>,
    places: places::Places,
    hot: Option<usize>,

    capture: Option<capture::Capture>,
    capture_failed: bool,
    canvas: Canvas,
    surface: Surface,
    text: Text,
    timer_on: bool,
    dirty: bool,
    /// Dernière taille de coin envoyée aux enclos/widgets pour les découper.
    clip_d: i32,

    /// Élément de la réserve en cours de glissement (vrai glisser-déposer Windows).
    glisse: Option<PathBuf>,
    /// Case survolée par des fichiers glissés.
    cible: Option<usize>,
}

impl App {
    fn new(hwnd: HWND) -> Self {
        let mut app = Self {
            hwnd,
            scale: 1.0,
            size: 1,
            pos: (0, 0),
            monitor: HMONITOR::default(),
            cap_origin: (0, 0),
            closed_d: 0.0,
            hover_d: 0.0,
            open_d: 0.0,
            max_d: 0.0,
            d: 0.0,
            target: 0.0,
            open: false,
            hovering: false,
            drag: Drag::None,
            items: Vec::new(),
            cases: Vec::new(),
            places: places::Places::charger(),
            hot: None,
            capture: None,
            capture_failed: false,
            canvas: Canvas::new(1, 1),
            surface: unsafe { Surface::new(1, 1) },
            text: Text::new(),
            timer_on: false,
            dirty: true,
            clip_d: -1,
            glisse: None,
            cible: None,
        };
        app.relayout();
        app.refresh_items();
        app
    }

    /// Calcule la taille et la position selon le moniteur principal et sa mise à l'échelle.
    /// L'écran du rabat, en entier.
    fn ecran(&self) -> RECT {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetMonitorInfoW(self.monitor, &mut mi) };
        mi.rcMonitor
    }

    fn relayout(&mut self) {
        unsafe {
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx as f32 / 96.0;

            self.monitor = mon;
            self.scale = scale;
            let cfg = config::get();
            self.closed_d = cfg.taille_ferme as f32 * scale;
            self.hover_d = self.closed_d + 16.0 * scale;
            self.open_d = cfg.taille_ouvert as f32 * scale;
            self.max_d = self.open_d + 80.0 * scale;
            self.size = (self.max_d + 40.0 * scale).ceil() as i32;

            let work = mi.rcWork;
            let (left, bottom) = flips();
            self.pos = (
                if left { work.left } else { work.right - self.size },
                if bottom { work.bottom - self.size } else { work.top },
            );
            self.cap_origin = (self.pos.0 - mi.rcMonitor.left, self.pos.1 - mi.rcMonitor.top);

            let wanted = if self.open { self.open_d } else { self.closed_d };
            self.d = wanted;
            self.target = wanted;

            self.canvas = Canvas::new(self.size, self.size);
            self.surface = Surface::new(self.size, self.size);
            self.capture = None;
            self.capture_failed = false;
            self.placer();
            self.dirty = true;

            let after = if topmost() { HWND_TOPMOST } else { HWND_BOTTOM };
            if !topmost() {
                let _ = SetWindowPos(self.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            let _ = SetWindowPos(self.hwnd, after, self.pos.0, self.pos.1, self.size, self.size, SWP_NOACTIVATE);
        }
        self.redraw();
    }

    fn refresh_items(&mut self) {
        // On réutilise les icônes déjà extraites pour les éléments inchangés.
        let mut old: HashMap<PathBuf, stash::Item> = self.items.drain(..).map(|it| (it.path.clone(), it)).collect();
        self.items = stash::list()
            .into_iter()
            .map(|p| old.remove(&p).unwrap_or_else(|| stash::load_item(p)))
            .collect();
        self.placer();
        self.hot = None;
        self.dirty = true;
    }

    fn noms(&self) -> Vec<String> {
        self.items.iter().map(|it| it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect()
    }

    /// Donne une case à chaque élément ; ceux qui en ont déjà une la gardent.
    fn placer(&mut self) {
        let (cases, change) = self.places.attribuer(&self.noms(), self.cells(self.open_d).len());
        self.cases = cases;
        if change {
            self.enregistrer_places();
        }
    }

    fn enregistrer_places(&mut self) {
        let noms = self.noms();
        self.places.oublier_absents(&noms);
        self.places.enregistrer();
    }

    /// La case la plus proche d'un point ; seulement parmi les cases libres si `libre`.
    fn case_proche(&self, x: i32, y: i32, libre: bool) -> Option<usize> {
        let cells = self.cells(self.open_d);
        let n = places::utilisables(self.items.len(), cells.len());
        let demi = (CELL * self.scale) as i32 / 2;
        (0..n).filter(|c| !libre || !self.cases.contains(&Some(*c))).min_by_key(|&c| {
            let (dx, dy) = ((cells[c].0 + demi - x) as i64, (cells[c].1 + demi - y) as i64);
            dx * dx + dy * dy
        })
    }

    /// Un élément de la réserve est lâché à un autre endroit de la réserve.
    fn deplacer(&mut self, idx: usize, x: i32, y: i32) {
        let Some(c) = self.case_proche(x, y, false).filter(|_| idx < self.items.len()) else { return };
        let noms = self.noms();
        self.places.poser(&noms, &mut self.cases, idx, c);
        self.enregistrer_places();
        self.dirty = true;
    }

    /// Des fichiers viennent d'arriver, lâchés en (x, y) : ils vont dans les cases libres
    /// les plus proches. `avant` : ce que la réserve contenait déjà.
    fn installer_nouveaux(&mut self, avant: &[PathBuf], x: i32, y: i32) {
        let noms = self.noms();
        let nouveaux: Vec<usize> = (0..self.items.len()).filter(|&i| !avant.contains(&self.items[i].path)).collect();
        for &i in &nouveaux {
            self.cases[i] = None;
        }
        for &i in &nouveaux {
            if let Some(c) = self.case_proche(x, y, true) {
                self.places.poser(&noms, &mut self.cases, i, c);
            }
        }
        self.enregistrer_places();
        self.dirty = true;
    }

    // --- géométrie --------------------------------------------------------

    /// u = distance au bord vertical du coin, v = distance au bord horizontal.
    fn uv(&self, x: i32, y: i32) -> (f32, f32) {
        let (left, bottom) = flips();
        let u = if left { x } else { self.size - 1 - x };
        let v = if bottom { self.size - 1 - y } else { y };
        (u as f32 + 0.5, v as f32 + 0.5)
    }

    fn in_reserve(&self, x: i32, y: i32) -> bool {
        let (u, v) = self.uv(x, y);
        x >= 0 && y >= 0 && x < self.size && y < self.size && u + v < self.d
    }

    fn in_flap(&self, x: i32, y: i32) -> bool {
        let (u, v) = self.uv(x, y);
        u + v >= self.d && u <= self.d && v <= self.d && x >= 0 && y >= 0
    }

    /// Cases disponibles dans un triangle révélé de taille `d`, du coin vers l'extérieur.
    /// Le numéro d'une case ne dépend pas de `d`.
    fn cells(&self, d: f32) -> Vec<(i32, i32)> {
        let c = CELL * self.scale;
        let p = PAD * self.scale;
        let mut out = Vec::new();
        for diag in 0..16 {
            for r in 0..=diag {
                let col = diag - r;
                let u1 = p + (col as f32 + 1.0) * c;
                let v1 = p + (r as f32 + 1.0) * c;
                if u1 + v1 <= d - p * 0.5 {
                    // Case calculée pour le coin haut-droit, puis retournée si besoin.
                    let (left, bottom) = flips();
                    let ci = c as i32;
                    let x = self.size - u1 as i32;
                    let y = (p + r as f32 * c) as i32;
                    out.push((
                        if left { self.size - x - ci } else { x },
                        if bottom { self.size - y - ci } else { y },
                    ));
                }
            }
        }
        out
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        if !self.in_reserve(x, y) {
            return None;
        }
        let c = (CELL * self.scale) as i32;
        let case = self.cells(self.d).iter().position(|&(cx, cy)| x >= cx && x < cx + c && y >= cy && y < cy + c)?;
        self.cases.iter().position(|p| *p == Some(case))
    }

    // --- animation / capture ----------------------------------------------

    /// Un point de la réserve ouverte, près du coin de l'écran.
    fn dans_la_reserve(&self) -> POINT {
        let (left, bottom) = flips();
        let k = (self.open_d * 0.25) as i32;
        POINT {
            x: self.pos.0 + if left { k } else { self.size - k },
            y: self.pos.1 + if bottom { self.size - k } else { k },
        }
    }

    fn set_open(&mut self, open: bool) {
        self.open = open;
        self.target = if open { self.open_d } else if self.hovering { self.hover_d } else { self.closed_d };
        if open {
            self.refresh_items();
        }
        self.start_timer();
    }

    fn start_timer(&mut self) {
        if !self.timer_on {
            unsafe { SetTimer(self.hwnd, TIMER_ID, 15, None) };
            self.timer_on = true;
        }
    }

    fn needs_live(&self) -> bool {
        self.open || self.hovering || !matches!(self.drag, Drag::None) || self.d > self.closed_d + 0.5
    }

    fn tick(&mut self) {
        let mut changed = false;
        if !matches!(self.drag, Drag::Corner { .. }) {
            let diff = self.target - self.d;
            if diff.abs() > 0.4 {
                self.d += diff * 0.22;
                changed = true;
            } else if diff != 0.0 {
                self.d = self.target;
                changed = true;
            }
        }

        let live = self.needs_live();
        if live && self.capture.is_none() && !self.capture_failed && !paper_back() {
            let region = (self.cap_origin.0, self.cap_origin.1, self.size as u32, self.size as u32);
            match capture::Capture::new(self.monitor, region) {
                Ok(c) => self.capture = Some(c),
                Err(_) => self.capture_failed = true, // on retombe sur un rabat « papier »
            }
        } else if (!live || paper_back()) && self.capture.is_some() {
            self.capture = None;
            changed = true;
        }
        if let Some(c) = &mut self.capture {
            changed |= c.poll();
        }

        if changed || self.dirty {
            self.redraw();
        }
        if !live && !changed && self.timer_on {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ID);
            }
            self.timer_on = false;
            // Refermé : il se repose sur le bureau.
            if !self.open && RABAT_DEVANT.swap(false, Ordering::Relaxed) && !topmost() {
                unsafe {
                    let _ = SetWindowPos(self.hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }

    // --- dessin -----------------------------------------------------------

    fn redraw(&mut self) {
        self.dirty = false;
        let cap = self.capture.as_ref().filter(|c| c.has_frame).map(|c| c.pixels.as_slice());
        let (left, bottom) = flips();
        render::draw_fold(&mut self.canvas, self.d, self.scale, cap, left, bottom, reserve_color());

        let fade = ((self.d - self.closed_d) / (self.open_d * 0.5)).clamp(0.0, 1.0);
        if fade > 0.05 {
            self.draw_items(fade);
        }
        self.present();
        self.clip_desktop_items();
    }

    /// Les enclos et widgets sous le rabat sont découpés : le coin de la page
    /// (le carré de côté d) se replie avec tout ce qui est posé dessus.
    fn clip_desktop_items(&mut self) {
        // Rabat désactivé : plus rien n'est découpé.
        let d = if config::get().rabat { self.d.round() as i32 } else { 0 };
        if d == self.clip_d {
            return;
        }
        self.clip_d = d;
        if d == 0 {
            enclos::corner_clip(None);
            return;
        }
        let (left, bottom) = flips();
        let (x0, y0, s) = (self.pos.0, self.pos.1, self.size);
        let x = if left { x0 } else { x0 + s - d };
        let y = if bottom { y0 + s - d } else { y0 };
        enclos::corner_clip(Some(RECT { left: x, top: y, right: x + d, bottom: y + d }));
    }

    fn draw_items(&mut self, fade: f32) {
        let s = self.scale;
        let size = self.size;
        let d = self.d;
        let (left, bottom) = flips();
        let clip = move |x: i32, y: i32| {
            let u = if left { x } else { size - 1 - x };
            let v = if bottom { size - 1 - y } else { y };
            (u as f32 + 0.5) + (v as f32 + 0.5) < d - 1.0
        };
        let cells = self.cells(self.d);
        let c = (CELL * s) as i32;
        let font = 12.0 * s;
        let icon_px = (44.0 * s) as i32;
        let dragging = self.glisse.as_ref().and_then(|g| self.items.iter().position(|it| it.path == *g));

        if self.items.is_empty() {
            let (cu, cv) = (d * 0.34, d * 0.30);
            for (k, (line, sz, op)) in [(tr("Réserve vide", "Stash is empty"), 15.0 * s, 0.9), (tr("Glisse des fichiers ici", "Drop files here"), 12.0 * s, 0.6)]
                .into_iter()
                .enumerate()
            {
                let tw = self.text.measure(line, sz);
                let mid_x = if left { cu } else { size as f32 - cu };
                let mid_y = if bottom { size as f32 - cv - 20.0 * s } else { cv };
                let x = mid_x - tw / 2.0;
                let y = mid_y - 14.0 * s + k as f32 * 22.0 * s;
                self.text.draw(&mut self.canvas, x, y, line, sz, [235, 235, 240], op * fade, &clip);
            }
            return;
        }

        // Fichiers au-dessus de la réserve : la case où ils iront.
        if let Some(&(cx, cy)) = self.cible.and_then(|k| cells.get(k)) {
            self.canvas.fill_rect(cx + 3, cy + 3, c - 6, c - 6, [0, 120, 215], 0.35 * fade, &clip);
        }

        // Plus assez de place : le nombre d'éléments cachés, dans la dernière case.
        let caches = self.cases.iter().filter(|p| p.is_none()).count();
        if caches > 0 {
            let total = self.cells(self.open_d).len();
            if let Some(&(cx, cy)) = total.checked_sub(1).and_then(|k| cells.get(k)) {
                let label = format!("+{caches}");
                let tw = self.text.measure(&label, 20.0 * s);
                self.text.draw(&mut self.canvas, cx as f32 + (c as f32 - tw) / 2.0, cy as f32 + c as f32 * 0.32, &label, 20.0 * s, [235, 235, 240], 0.85 * fade, &clip);
            }
        }

        for i in 0..self.items.len() {
            let Some(&(cx, cy)) = self.cases.get(i).copied().flatten().and_then(|k| cells.get(k)) else { continue };
            if self.hot == Some(i) || dragging == Some(i) {
                self.canvas.fill_rect(cx + 3, cy + 3, c - 6, c - 6, [255, 255, 255], 0.10 * fade, &clip);
            }
            let op = if dragging == Some(i) { 0.5 } else { 1.0 } * fade;
            if let Some(icon) = &self.items[i].icon {
                self.canvas.draw_image(icon, cx + (c - icon_px) / 2, cy + (6.0 * s) as i32, icon_px, op, &clip);
            }
            let name = self.items[i].name.clone();
            let lines = self.text.wrap2(&name, font, c as f32 - 8.0 * s);
            for (k, line) in lines.iter().enumerate() {
                let tw = self.text.measure(line, font);
                let x = cx as f32 + (c as f32 - tw) / 2.0;
                let y = cy as f32 + 6.0 * s + icon_px as f32 + 2.0 * s + k as f32 * font * 1.25;
                self.text.draw(&mut self.canvas, x, y, line, font, [240, 240, 244], op, &clip);
            }
        }

    }

    fn present(&mut self) {
        unsafe {
            let n = (self.size * self.size) as usize;
            if self.surface.bits.is_null() || self.canvas.px.len() != n {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, n);
            let screen = GetDC(HWND::default());
            let dst = POINT { x: self.pos.0, y: self.pos.1 };
            let src = POINT { x: 0, y: 0 };
            let sz = SIZE { cx: self.size, cy: self.size };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(self.hwnd, screen, Some(&dst), Some(&sz), self.surface.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            ReleaseDC(HWND::default(), screen);
        }
    }
}

// ---------------------------------------------------------------------------
// Menus et actions (hors de l'emprunt de l'état : ils lancent des boucles modales)

fn menu(hwnd: HWND, entries: &[(u32, &str, bool)]) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for &(id, label, checked) in entries {
            if id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let wl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(m, flags, id as usize, PCWSTR(wl.as_ptr()));
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = menu::suivre(m, TPM_LEFTALIGN, pt, hwnd);
        let _ = DestroyMenu(m);
        cmd
    }
}

fn move_and_refresh(hwnd: HWND, items: &[PathBuf], dest: &std::path::Path) {
    stash::move_to(hwnd, items, dest);
    with_app(|a| {
        a.refresh_items();
        a.start_timer();
    });
}

/// Affiche le rabat, ou le cache s'il est désactivé.
fn montrer_rabat(hwnd: HWND) {
    let c = config::get();
    let suivre = c.rabat && c.au_dessus && c.rabat_plein_ecran;
    if !suivre {
        RABAT_CACHE.store(false, Ordering::Relaxed);
    }
    let on = c.rabat && !RABAT_CACHE.load(Ordering::Relaxed);
    if !on {
        with_app(|a| a.set_open(false));
    }
    unsafe {
        if suivre {
            SetTimer(hwnd, PLEIN_TIMER, 1000, None);
        } else {
            let _ = KillTimer(hwnd, PLEIN_TIMER);
        }
        let _ = ShowWindow(hwnd, if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

/// Cache le rabat pendant un jeu ou une vidéo en plein écran sur son écran, puis le remet.
fn suivre_plein_ecran(hwnd: HWND) {
    // Demandé par son raccourci, ou un fichier en route vers une fenêtre : il reste.
    let plein = with_app(|a| !RABAT_DEVANT.load(Ordering::Relaxed) && a.glisse.is_none() && ilot::fullscreen_app(&a.ecran()));
    if let Some(plein) = plein {
        if RABAT_CACHE.swap(plein, Ordering::Relaxed) != plein {
            montrer_rabat(hwnd);
        }
    }
}

/// Un raccourci clavier a été tapé.
fn raccourci(hwnd: HWND, a: Action) {
    if a != Action::EnclosDevant {
        devant::quitter();
    }
    match a {
        Action::EnclosDevant => {
            if !devant::basculer() {
                tray_bulle(hwnd, tr("Aucun enclos ni widget", "No pen or widget"), tr("Dessine un rectangle sur le bureau vide pour en créer un.", "Draw a rectangle on the empty desktop to create one."));
            }
        }
        Action::EnclosCacher => enclos::toggle_hidden(),
        Action::Rabat => raccourci_rabat(hwnd),
        Action::Ilot | Action::Notifs | Action::Presse => {
            let page = match a {
                Action::Notifs => Some(ilot::P_NOTIFS),
                Action::Presse => Some(ilot::P_PRESSE),
                _ => None,
            };
            // Désactivé : on montre où l'activer.
            if !ilot::ouvrir(page, true) {
                reglages::open_tab(reglages::onglet::ILOT);
            }
        }
        Action::Dock => {
            config::update(|c| c.dock = !c.dock);
            dock::config_changed();
            reglages::refresh();
        }
        Action::Applis => lanceur::basculer_ici(),
        Action::Reglages => reglages::open(),
        Action::Mosaique => {
            config::update(|c| c.mosaique = !c.mosaique);
            mosaique::config_changed();
            raccourcis::appliquer();
            reglages::refresh();
        }
        a => {
            if let Some(o) = a.ordre() {
                mosaique::demander(o);
            }
        }
    }
}

/// Ouvre le rabat devant les fenêtres, ou le referme s'il est ouvert et bien en vue.
fn raccourci_rabat(hwnd: HWND) {
    if !config::get().rabat {
        config::update(|c| c.rabat = true);
        montrer_rabat(hwnd);
        reglages::refresh();
    }
    let Some((ouvert, coin)) = with_app(|a| (a.open, a.dans_la_reserve())) else { return };
    unsafe {
        if ouvert && WindowFromPoint(coin) == hwnd {
            with_app(|a| a.set_open(false));
        } else {
            RABAT_DEVANT.store(true, Ordering::Relaxed);
            if RABAT_CACHE.swap(false, Ordering::Relaxed) {
                montrer_rabat(hwnd);
            }
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            with_app(|a| a.set_open(true));
        }
    }
}

fn tray_menu(hwnd: HWND) {
    let rabat = config::get().rabat;
    let open = with_app(|a| a.open).unwrap_or(false);
    let maj = match update::etat() {
        update::Etat::Disponible(r) => Some(format!("{} {}…", tr("Mettre à jour vers", "Update to"), r.version)),
        _ => None,
    };
    let c = config::get();
    let mut e: Vec<Entry> = Vec::new();
    if let Some(m) = &maj {
        e.push(Entry::Item(14, m, false));
        e.push(Entry::Sep);
    }
    let rabat_nom = match (rabat, open) {
        (false, _) => tr("Afficher le rabat", "Show the flap"),
        (_, true) => tr("Fermer le rabat", "Close the flap"),
        _ => tr("Ouvrir le rabat", "Open the flap"),
    };
    let cacher = if enclos::hidden() { tr("Montrer les enclos", "Show pens") } else { tr("Cacher les enclos", "Hide pens") };
    let [rabat_nom, devant, cacher, le_dock, mosaique, reglages] = [
        (rabat_nom, Action::Rabat),
        (tr("Enclos devant les fenêtres", "Pens in front of windows"), Action::EnclosDevant),
        (cacher, Action::EnclosCacher),
        (tr("Afficher le dock", "Show the dock"), Action::Dock),
        (tr("Ranger les fenêtres en mosaïque", "Tile the windows"), Action::Mosaique),
        (tr("Réglages…", "Settings…"), Action::Reglages),
    ]
    .map(|(nom, a)| raccourcis::avec(nom, a));
    e.extend([
        Entry::Item(1, &rabat_nom, false),
        Entry::Item(2, tr("Ouvrir le dossier de la réserve", "Open the stash folder"), false),
        Entry::Sep,
        Entry::Item(6, tr("Nouvel enclos", "New pen"), false),
        Entry::Item(7, tr("Nouvel enclos dossier…", "New folder pen…"), false),
        Entry::Sub(tr("Nouveau widget", "New widget"), widgets::menu_sortes(30)),
        Entry::Item(15, &devant, false),
        Entry::Item(8, &cacher, false),
        Entry::Item(9, tr("Verrouiller les enclos et les widgets", "Lock pens and widgets"), c.enclos_verrou),
        Entry::Sep,
        Entry::Item(10, tr("Afficher l'îlot", "Show the island"), c.ilot),
        Entry::Item(12, &le_dock, c.dock),
        Entry::Item(16, &mosaique, c.mosaique),
        Entry::Item(13, tr("Le dock remplace la barre des tâches", "The dock replaces the taskbar"), c.dock_barre),
        Entry::Sep,
        Entry::Item(3, &reglages, false),
        Entry::Item(5, tr("Quitter Ferrisdesk", "Quit Ferrisdesk"), false),
    ]);
    let cmd = enclos::show_menu(hwnd, &e);
    match cmd {
        1 if !rabat => {
            config::update(|c| c.rabat = true);
            montrer_rabat(hwnd);
            with_app(|a| a.set_open(true));
        }
        1 => {
            with_app(|a| a.set_open(!a.open));
        }
        2 => stash::open(&stash::stash_dir()),
        15 => raccourci(hwnd, Action::EnclosDevant),
        16 => raccourci(hwnd, Action::Mosaique),
        3 => reglages::open(),
        6 => enclos::command(enclos::CMD_NEW),
        7 => enclos::command(enclos::CMD_NEW_FOLDER),
        8 => enclos::command(enclos::CMD_TOGGLE),
        9 => {
            config::update(|c| c.enclos_verrou = !c.enclos_verrou);
            enclos::config_changed();
        }
        10 => {
            config::update(|c| c.ilot = !c.ilot);
            ilot::config_changed();
        }
        30..=39 => widgets::create((cmd - 30) as usize),
        12 => {
            config::update(|c| c.dock = !c.dock);
            dock::config_changed();
        }
        13 => {
            config::update(|c| c.dock_barre = !c.dock_barre);
            dock::config_changed();
        }
        14 => reglages::open_tab(reglages::onglet::A_PROPOS),
        5 => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

fn add_tray(hwnd: HWND) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: stash::app_icon(true),
            ..Default::default()
        };
        for (i, c) in "Ferrisdesk".encode_utf16().enumerate() {
            nid.szTip[i] = c;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// Petite bulle d'information au-dessus de l'icône de la zone de notification.
fn tray_bulle(hwnd: HWND, titre: &str, texte: &str) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        for (i, c) in titre.encode_utf16().take(nid.szInfoTitle.len() - 1).enumerate() {
            nid.szInfoTitle[i] = c;
        }
        for (i, c) in texte.encode_utf16().take(nid.szInfo.len() - 1).enumerate() {
            nid.szInfo[i] = c;
        }
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn remove_tray(hwnd: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

// ---------------------------------------------------------------------------
// Procédure de fenêtre

/// Des fichiers passent au-dessus du rabat : montre la case où ils iront.
fn survol_reserve(_: HWND, p: Option<(i32, i32)>) -> Option<DROPEFFECT> {
    with_app(|a| {
        // Un élément de la réserve peut prendre une case occupée (échange), pas un nouveau.
        let libre = a.glisse.is_none();
        let cible = p.filter(|p| a.open && a.in_reserve(p.0, p.1)).and_then(|p| a.case_proche(p.0, p.1, libre));
        if cible != a.cible {
            a.cible = cible;
            a.redraw();
        }
    });
    None
}

fn mouse_pos(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

static mut TASKBAR_CREATED: u32 = 0;

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Reste collé au bureau : sous toutes les autres fenêtres (sauf si « au-dessus »).
            WM_WINDOWPOSCHANGING => {
                if !topmost() {
                    let pos = &mut *(lp.0 as *mut WINDOWPOS);
                    pos.hwndInsertAfter = HWND_BOTTOM;
                    pos.flags &= !SWP_NOZORDER;
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),

            WM_TIMER => {
                if wp.0 == MAJ_TIMER {
                    // Première recherche 20 s après le démarrage, puis toutes les 6 heures.
                    SetTimer(hwnd, MAJ_TIMER, 6 * 3600 * 1000, None);
                    if config::get().maj_auto || update_immediate(&std::env::args().collect::<Vec<_>>()) {
                        update::verifier(hwnd, true);
                    }
                } else if wp.0 == PLEIN_TIMER {
                    suivre_plein_ecran(hwnd);
                } else if wp.0 == POLL_TIMER {
                    enclos::poll();
                    // Un fichier a pu entrer dans la réserve ou en sortir sans passer par nous.
                    with_app(|a| {
                        if a.open && a.glisse.is_none() && !stash::list().iter().eq(a.items.iter().map(|it| &it.path)) {
                            a.refresh_items();
                            a.start_timer();
                        }
                    });
                } else {
                    with_app(|a| a.tick());
                }
                LRESULT(0)
            }

            enclos::WM_DESKTOP_DBLCLK => {
                enclos::desktop_dblclick(wp.0 as u32 as i32, lp.0 as i32);
                LRESULT(0)
            }

            enclos::WM_DESKTOP_DOWN => {
                enclos::desktop_down(wp.0 as u32 as i32, lp.0 as i32);
                LRESULT(0)
            }

            enclos::WM_DESKTOP_UP => {
                enclos::desktop_up(wp.0 as u32 as i32, lp.0 as i32);
                LRESULT(0)
            }

            enclos::WM_CLIC_DROIT => {
                demarrer_epingler::clic_droit(hwnd, wp.0 as u32 as i32, lp.0 as i32);
                LRESULT(0)
            }

            demarrer_epingler::WM_PROPOSER => {
                demarrer_epingler::proposer();
                LRESULT(0)
            }

            widgets::WM_AGENDA => {
                widgets::agenda_changed();
                reglages::refresh();
                LRESULT(0)
            }

            widgets::WM_WIDGET_CMD => {
                widgets::command(wp.0);
                LRESULT(0)
            }

            enclos::WM_ENCLOS_CMD => {
                enclos::command(wp.0);
                LRESULT(0)
            }

            WM_MOUSEMOVE => {
                let (x, y) = mouse_pos(lp);
                // Glisser un élément de la réserve : vrai glisser-déposer Windows.
                let sorti = with_app(|a| {
                    let Drag::Item { idx, start } = a.drag else { return None };
                    if (x - start.0).abs() + (y - start.1).abs() <= 6 {
                        return None;
                    }
                    a.drag = Drag::None;
                    a.hot = None;
                    a.glisse = a.items.get(idx).map(|it| it.path.clone());
                    a.redraw();
                    a.glisse.clone()
                })
                .flatten();
                if let Some(p) = sorti {
                    let _ = ReleaseCapture();
                    let pose = bureau::Pose::preparer();
                    stash::drag_out(hwnd, &[p]);
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    pose.placer_nouveaux(pt.x, pt.y);
                    with_app(|a| {
                        a.glisse = None;
                        a.cible = None;
                        a.refresh_items();
                        a.start_timer();
                    });
                    return LRESULT(0);
                }
                with_app(|a| {
                    if !a.hovering {
                        a.hovering = true;
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: a.hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        if !a.open {
                            a.target = a.hover_d;
                        }
                        a.start_timer();
                    }
                    let mut drag = std::mem::replace(&mut a.drag, Drag::None);
                    match &mut drag {
                        Drag::Corner { start, moved } => {
                            if (x - start.0).abs() + (y - start.1).abs() > 4 {
                                *moved = true;
                            }
                            if *moved {
                                // La pointe du rabat suit le curseur : pointe = (d, d).
                                let (u, v) = a.uv(x, y);
                                a.d = ((u + v) / 2.0).clamp(a.closed_d, a.max_d);
                                a.dirty = true;
                            }
                        }
                        Drag::Item { .. } => {}
                        Drag::None => {
                            let hot = a.item_at(x, y);
                            if hot != a.hot {
                                a.hot = hot;
                                a.dirty = true;
                            }
                        }
                    }
                    a.drag = drag;
                    a.start_timer();
                });
                LRESULT(0)
            }

            WM_MOUSELEAVE => {
                with_app(|a| {
                    a.hovering = false;
                    a.hot = None;
                    if !a.open && matches!(a.drag, Drag::None) {
                        a.target = a.closed_d;
                    }
                    a.dirty = true;
                    a.start_timer();
                });
                LRESULT(0)
            }

            WM_LBUTTONDOWN => {
                let (x, y) = mouse_pos(lp);
                with_app(|a| {
                    if a.in_flap(x, y) {
                        a.drag = Drag::Corner { start: (x, y), moved: false };
                        SetCapture(a.hwnd);
                    } else if let Some(idx) = a.item_at(x, y) {
                        a.drag = Drag::Item { idx, start: (x, y) };
                        SetCapture(a.hwnd);
                    }
                });
                LRESULT(0)
            }

            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                with_app(|a| {
                    let drag = std::mem::replace(&mut a.drag, Drag::None);
                    a.dirty = true;
                    a.start_timer();
                    match drag {
                        Drag::Corner { moved: true, .. } => {
                            let open = a.d > (a.closed_d + a.open_d) * 0.4;
                            a.set_open(open);
                        }
                        _ => {}
                    }
                });
                LRESULT(0)
            }

            WM_LBUTTONDBLCLK => {
                let (x, y) = mouse_pos(lp);
                let to_open = with_app(|a| {
                    if a.in_flap(x, y) {
                        a.set_open(!a.open);
                        None
                    } else {
                        a.item_at(x, y).and_then(|i| a.items.get(i)).map(|it| it.path.clone())
                    }
                })
                .flatten();
                if let Some(p) = to_open {
                    stash::open(&p);
                    // Venu devant par un raccourci, il couvrirait ce qu'on vient d'ouvrir.
                    if RABAT_DEVANT.load(Ordering::Relaxed) {
                        with_app(|a| a.set_open(false));
                    }
                }
                LRESULT(0)
            }

            WM_RBUTTONUP => {
                let (x, y) = mouse_pos(lp);
                let target = with_app(|a| {
                    if let Some(i) = a.item_at(x, y) {
                        Some(Some(a.items[i].path.clone()))
                    } else if a.in_reserve(x, y) || a.in_flap(x, y) {
                        Some(None)
                    } else {
                        None
                    }
                })
                .flatten();
                match target {
                    Some(Some(path)) => match menu(hwnd, &[(1, tr("Ouvrir", "Open"), false), (2, tr("Remettre sur le bureau", "Put back on the desktop"), false), (3, tr("Afficher dans l'Explorateur", "Show in File Explorer"), false)]) {
                        1 => stash::open(&path),
                        2 => move_and_refresh(hwnd, &[path], &stash::desktop_dir()),
                        3 => stash::reveal(&path),
                        _ => {}
                    },
                    Some(None) => {
                        let open = with_app(|a| a.open).unwrap_or(false);
                        match menu(hwnd, &[(1, tr("Tout remettre sur le bureau", "Put everything back on the desktop"), false), (2, tr("Ouvrir le dossier de la réserve", "Open the stash folder"), false), (3, tr("Réglages…", "Settings…"), false), (0, "", false), (4, if open { tr("Fermer", "Close") } else { tr("Ouvrir", "Open") }, false)]) {
                            1 => move_and_refresh(hwnd, &stash::list(), &stash::desktop_dir()),
                            2 => stash::open(&stash::stash_dir()),
                            3 => reglages::open(),
                            4 => {
                                with_app(|a| a.set_open(!a.open));
                            }
                            _ => {}
                        }
                    }
                    None => {}
                }
                LRESULT(0)
            }

            // Fichiers glissés depuis le bureau ou l'Explorateur.
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut c_void);
                let n = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::new();
                for i in 0..n {
                    let len = DragQueryFileW(hdrop, i, None) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                }
                let mut pt = POINT::default();
                let _ = DragQueryPoint(hdrop, &mut pt);
                DragFinish(hdrop);
                let stash_dir = stash::stash_dir();
                // Un élément de la réserve lâché dans la réserve : il change seulement de case.
                if let Some(p) = paths.iter().find(|p| p.parent() == Some(stash_dir.as_path())).cloned() {
                    with_app(|a| {
                        if let (true, Some(i)) = (a.open, a.items.iter().position(|it| it.path == p)) {
                            a.deplacer(i, pt.x, pt.y);
                            a.start_timer();
                        }
                    });
                }
                paths.retain(|p| p.parent() != Some(stash_dir.as_path()));
                if !paths.is_empty() {
                    let avant = stash::list();
                    move_and_refresh(hwnd, &paths, &stash_dir);
                    with_app(|a| {
                        if a.open {
                            a.installer_nouveaux(&avant, pt.x, pt.y);
                        }
                        if !a.open {
                            a.set_open(true);
                        }
                    });
                }
                LRESULT(0)
            }

            WM_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    // (Le rabat s'ouvre par son coin, le raccourci ou le menu du clic droit.)
                    WM_LBUTTONUP => reglages::open(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(hwnd),
                    // Clic sur la bulle « nouvelle version » : l'onglet À propos.
                    0x405 => reglages::open_tab(reglages::onglet::A_PROPOS),
                    _ => {}
                }
                LRESULT(0)
            }

            WM_ACCUEIL => {
                reglages::ouvrir_accueil();
                LRESULT(0)
            }
            WM_OPEN_SETTINGS => {
                match wp.0 {
                    1 => reglages::ouvrir_restaure(),
                    _ => reglages::open(),
                }
                LRESULT(0)
            }

            // Mise à jour : état changé (0), version trouvée (1), installée (2).
            update::WM_MAJ => {
                reglages::refresh();
                match wp.0 {
                    1 => {
                        if let update::Etat::Disponible(r) = update::etat() {
                            tray_bulle(hwnd, tr("Mise à jour disponible", "Update available"), &format!("Ferrisdesk {} : {}", r.version, tr("clique pour l'installer", "click to install it")));
                        }
                    }
                    2 => {
                        RELANCE.store(true, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }

            // Un réglage a changé dans la fenêtre de réglages.
            reglages::WM_CONFIG => {
                reglages::config_handled();
                stash::menu_bureau(config::get().menu_bureau);
                enclos::config_changed();
                widgets::config_changed();
                ilot::config_changed();
                dock::config_changed();
                lanceur::config_changed();
                mosaique::config_changed();
                bureaux_vue::config_changed();
                bulles::config_changed();
                touche_capture(hwnd);
                if raccourcis::appliquer() {
                    reglages::refresh();
                }
                with_app(|a| {
                    a.relayout();
                    a.set_open(a.open);
                });
                montrer_rabat(hwnd);
                LRESULT(0)
            }

            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
                with_app(|a| a.relayout());
                if msg == WM_DISPLAYCHANGE {
                    // Écran branché, débranché ou déplacé : un dock et un îlot par écran.
                    ilot::config_changed();
                    dock::config_changed();
                    bureaux_vue::config_changed();
                }
                LRESULT(0)
            }

            bureaux::WM_BUREAUX => {
                ilot::bureaux_changes();
                bureaux_vue::bureaux_changes();
                reglages::refresh();
                LRESULT(0)
            }

            lanceur::touche_windows::WM_TOUCHE_WINDOWS => {
                devant::quitter();
                lanceur::basculer_ici();
                LRESULT(0)
            }

            WM_HOTKEY if wp.0 == TOUCHE_CAPTURE as usize => {
                extras::open_uri(w!("ms-screenclip:"));
                LRESULT(0)
            }
            WM_HOTKEY => {
                match raccourcis::action(wp.0) {
                    Some(a) => raccourci(hwnd, a),
                    // Échap : ferme d'abord le menu ouvert, puis les enclos.
                    None if extras::menu_ouvert() => {
                        menu::fermer();
                        let _ = EndMenu();
                    }
                    None => devant::quitter(),
                }
                LRESULT(0)
            }

            WM_CLOSE => {
                journal::log("WM_CLOSE reçu par la fenêtre principale");
                DefWindowProcW(hwnd, msg, wp, lp)
            }

            WM_QUERYENDSESSION | WM_ENDSESSION => {
                journal::log(&format!("Fin de session Windows (msg {msg:#x}, wp {}, lp {:#x})", wp.0, lp.0));
                // Windows ne ferme que nous (mise à jour, installation) et nous arrêtera de
                // force si ça traîne : on range tout de suite, sans attendre WM_ENDSESSION.
                if msg == WM_QUERYENDSESSION && lp.0 & ENDSESSION_CLOSEAPP as isize != 0 {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    return LRESULT(1);
                }
                if msg == WM_ENDSESSION && wp.0 != 0 {
                    gardien::fin_de_session();
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }

            WM_DESTROY => {
                journal::log("Fenêtre principale détruite : Ferrisdesk se ferme normalement");
                let _ = KillTimer(hwnd, POLL_TIMER);
                enclos::shutdown();
                widgets::shutdown();
                lanceur::fermer();
                mosaique::arreter();
                bulles::arreter();
                ilot::shutdown();
                dock::shutdown();
                bureaux_vue::arreter();
                verre::fin();
                // Les fichiers des enclos reviennent sur le bureau (sauf si on se relance aussitôt).
                if !RELANCE.load(Ordering::Relaxed) {
                    gardien::tout_remettre();
                }
                remove_tray(hwnd);
                APP.with(|a| {
                    if let Ok(mut g) = a.try_borrow_mut() {
                        *g = None;
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }

            _ => {
                // Explorer redémarré : on remet l'icône de la zone de notification.
                if msg != 0 && msg == TASKBAR_CREATED {
                    add_tray(hwnd);
                    dock::explorer_restarted();
                    ilot::explorer_restarted();
                    bulles::config_changed();
                    touche_capture(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

const TOUCHE_CAPTURE: i32 = 1;

/// Impr écran ouvre la capture de Windows. Normalement Windows s'en charge, mais sur
/// certains PC la touche ne fait plus rien ; s'il la tient déjà, la réserver échoue et
/// c'est lui qui répond. Désactivée dans ses réglages, elle reste désactivée.
fn touche_capture(hwnd: HWND) {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_SNAPSHOT};
    unsafe {
        let _ = UnregisterHotKey(hwnd, TOUCHE_CAPTURE);
        let (mut v, mut n) = (1u32, 4u32);
        let lu = RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Keyboard"), w!("PrintScreenKeyForSnippingEnabled"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut n));
        if config::get().impr_ecran && !(lu.is_ok() && v == 0) {
            let _ = RegisterHotKey(hwnd, TOUCHE_CAPTURE, MOD_NOREPEAT, VK_SNAPSHOT.0 as u32);
        }
    }
}

/// Une mise à jour vient d'être installée : le nouveau programme prend la suite.
static RELANCE: AtomicBool = AtomicBool::new(false);

/// `--mettre-a-jour` : cherche et installe tout de suite, sans attendre un clic.
fn update_immediate(args: &[String]) -> bool {
    args.iter().any(|a| a == "--mettre-a-jour")
}

fn main() {
    unsafe {
        // Après une mise à jour, le nouveau programme attend que l'ancien ait fini de quitter.
        let args: Vec<String> = std::env::args().collect();
        if gardien::role(&args) {
            return;
        }
        if args.iter().any(|a| a == logiciels::OPTION_TERMINAL) {
            logiciels::terminal();
            return;
        }
        if let Some(i) = args.iter().position(|a| a == "--apres-maj") {
            if let Some(pid) = args.get(i + 1).and_then(|p| p.parse::<u32>().ok()) {
                update::attendre_ancien(pid);
            }
        }
        if args.iter().any(|a| a == "--mettre-a-jour") {
            update::installer_automatiquement();
        }
        if gardien::se_detacher(&args) {
            return;
        }
        update::nettoyer();
        // Une seule instance à la fois.
        let _mutex = CreateMutexW(None, true, gardien::INSTANCE);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Déjà lancé : relancer Ferrisdesk ouvre ses réglages (ou l'accueil, sur demande).
            let quoi = if args.iter().any(|a| a == "--accueil") { WM_ACCUEIL } else { WM_OPEN_SETTINGS };
            // (Il démarre peut-être encore. Sans fenêtre au bout de ce temps, il est resté bloqué
            // en quittant, comme le pouvait la 0.2.14 : on prend sa place.)
            for _ in 0..80 {
                if let Ok(h) = FindWindowW(w!("FerrisdeskWindow"), PCWSTR::null()) {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let _ = PostMessageW(h, quoi, WPARAM(0), LPARAM(0));
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            journal::log("Un ancien Ferrisdesk est resté bloqué en quittant : on prend sa place");
        }

        journal::install();
        magasin::relance_apres_maj();
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // OLE (et pas seulement COM) : nécessaire pour le glisser-déposer des enclos.
        let _ = OleInitialize(None);
        stash::migrer_demarrage();
        gardien::lancer();
        let restaure = sauvegarde::au_demarrage();
        let _ = config::get(); // charge (ou crée) reglages.json
        TASKBAR_CREATED = RegisterWindowMessageW(w!("TaskbarCreated"));

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskWindow"),
            ..Default::default()
        };
        RegisterClassExW(&class);

        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskWindow"), w!("Ferrisdesk"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };

        // Clé de la compatibilité avec les fonds animés : notre fenêtre est
        // invisible pour la capture, qui voit donc le fond d'écran dessous.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        DragAcceptFiles(hwnd, true);
        glisser::accepter(hwnd, DROPEFFECT_MOVE, Some(survol_reserve));
        reglages::set_main(hwnd);

        // « Explorer redémarré » doit nous parvenir même si Ferrisdesk est lancé en administrateur.
        let _ = ChangeWindowMessageFilterEx(hwnd, TASKBAR_CREATED, MSGFLT_ALLOW, None);

        let app = App::new(hwnd);
        APP.with(|a| *a.borrow_mut() = Some(app));
        add_tray(hwnd);
        montrer_rabat(hwnd);
        gardien::reprendre();
        enclos::init(hwnd);
        widgets::init(hwnd);
        ilot::config_changed();
        reprise::au_demarrage();
        dock::config_changed();
        bulles::config_changed();
        uac::surveiller();
        touche_capture(hwnd);
        raccourcis::init(hwnd);
        lanceur::touche_windows::init(hwnd);
        lanceur::init();
        mosaique::config_changed();
        bureaux::surveiller(hwnd);
        bureaux_vue::config_changed();
        SetTimer(hwnd, POLL_TIMER, 2000, None);
        stash::menu_bureau(config::get().menu_bureau);
        if !config::get().accueil_fait || args.iter().any(|a| a == "--accueil") {
            let _ = PostMessageW(hwnd, WM_ACCUEIL, WPARAM(0), LPARAM(0));
        }
        if restaure {
            let _ = PostMessageW(hwnd, WM_OPEN_SETTINGS, WPARAM(1), LPARAM(0));
        }
        // Lancé depuis le menu du bureau alors que Ferrisdesk ne tournait pas.
        if args.iter().any(|a| a == "--reglages") {
            let _ = PostMessageW(hwnd, WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
        }
        // Recherche de mise à jour : 20 s après le démarrage (5 s avec --mettre-a-jour).
        SetTimer(hwnd, MAJ_TIMER, if update_immediate(&args) { 5_000 } else { 20_000 }, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        journal::log("Boucle de messages terminée : Ferrisdesk s'arrête");
        gardien::quitter(if RELANCE.load(Ordering::Relaxed) { gardien::CODE_RELANCE } else { 0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" fn inerte(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }

    /// Le rabat s'efface devant une appli en plein écran, puis revient. Sur un bureau à part,
    /// invisible : `cargo test rabat_plein_ecran_reel -- --ignored`
    #[test]
    #[ignore]
    fn rabat_plein_ecran_reel() {
        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        std::thread::spawn(|| unsafe {
            let b = CreateDesktopW(w!("FerrisdeskEssai"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            assert!(b != 0 && SetThreadDesktop(b) != 0);
            config::update(|c| {
                *c = config::Config::default();
                (c.rabat, c.au_dessus) = (true, true);
            });
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(inerte), hInstance: hinst, lpszClassName: w!("EssaiPlein"), ..Default::default() });
            let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let h = CreateWindowExW(ex, w!("EssaiPlein"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let app = App::new(h);
            APP.with(|a| *a.borrow_mut() = Some(app));
            montrer_rabat(h);
            let vu = || {
                std::thread::sleep(std::time::Duration::from_millis(300)); // la liste des fenêtres sert 250 ms
                suivre_plein_ecran(h);
                IsWindowVisible(h).as_bool()
            };
            let e = with_app(|a| a.ecran()).unwrap();
            assert!(vu(), "rien en plein écran");
            let fenetre = |haut: i32| {
                let f = CreateWindowExW(WS_EX_APPWINDOW, w!("EssaiPlein"), w!("Jeu"), WS_POPUP | WS_VISIBLE, e.left, e.top, e.right - e.left, haut, HWND::default(), HMENU::default(), hinst, None).unwrap();
                let _ = SetForegroundWindow(f);
                f
            };
            let petite = fenetre((e.bottom - e.top) / 2);
            assert!(vu(), "une fenêtre ordinaire ne le cache pas");
            let _ = DestroyWindow(petite);
            with_app(|a| a.set_open(true));
            let jeu = fenetre(e.bottom - e.top);
            assert!(!vu(), "caché pendant le jeu");
            assert!(!with_app(|a| a.open).unwrap(), "et refermé");
            montrer_rabat(h);
            assert!(!IsWindowVisible(h).as_bool(), "un réglage changé ne le ramène pas");
            raccourci_rabat(h);
            assert!(vu() && with_app(|a| a.open).unwrap(), "son raccourci le montre quand même");
            with_app(|a| a.set_open(false));
            RABAT_DEVANT.store(false, Ordering::Relaxed);
            assert!(!vu());
            config::update(|c| c.rabat_plein_ecran = false);
            montrer_rabat(h);
            assert!(IsWindowVisible(h).as_bool(), "option coupée");
            config::update(|c| c.rabat_plein_ecran = true);
            assert!(!vu());
            let _ = DestroyWindow(jeu);
            assert!(vu(), "le jeu est fermé");
            APP.with(|a| *a.borrow_mut() = None);
            let _ = DestroyWindow(h);
        })
        .join()
        .unwrap();
    }

    /// Le vrai rabat, ouvert devant les fenêtres par son raccourci, puis refermé (visible 3 s,
    /// dossier d'essai) : `cargo test --release rabat_devant_reel -- --ignored`
    #[test]
    #[ignore]
    fn rabat_devant_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = config::Config::default());
        let attendre = |ms: u128| {
            let t = std::time::Instant::now();
            let mut m = MSG::default();
            while t.elapsed().as_millis() < ms {
                unsafe {
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = OleInitialize(None);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: w!("EssaiRabat"), ..Default::default() });
            let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let h = CreateWindowExW(ex, w!("EssaiRabat"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let app = App::new(h);
            APP.with(|a| *a.borrow_mut() = Some(app));
            montrer_rabat(h);
            attendre(200);
            let dessus = || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            let ouvert = || with_app(|a| a.open).unwrap();
            assert!(!dessus() && !ouvert());
            raccourci(h, Action::Rabat);
            attendre(900);
            assert!(dessus() && ouvert());
            let coin = with_app(|a| a.dans_la_reserve()).unwrap();
            assert!(WindowFromPoint(coin) == h, "il est bien devant");
            raccourci(h, Action::Rabat);
            attendre(1200);
            assert!(!ouvert() && !dessus(), "refermé, il se repose sur le bureau");
            // Ouvert sur le bureau mais couvert par une fenêtre : le raccourci le fait venir.
            with_app(|a| a.set_open(true));
            attendre(700);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let cache = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, coin.x - 60, coin.y - 60, 120, 120, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let _ = SetWindowPos(cache, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            assert!(!dessus());
            raccourci(h, Action::Rabat);
            assert!(ouvert() && dessus() && WindowFromPoint(coin) == h);
            // (Sans la procédure du rabat : sa fermeture remettrait Windows comme avant.)
            APP.with(|a| *a.borrow_mut() = None);
            SetWindowLongPtrW(h, GWLP_WNDPROC, inerte as *const () as isize);
            let _ = DestroyWindow(cache);
            let _ = DestroyWindow(h);
        }
    }
}
