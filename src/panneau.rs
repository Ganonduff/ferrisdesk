//! Panneaux du dock, ouverts juste au-dessus du bouton cliqué :
//! icônes de notification, volume (avec un mélangeur par appli), réseau, agenda, et le
//! contenu d'un dossier (pile.rs).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::apercu::raccourcir;
use crate::config::{self, DockCote};
use crate::extras::{self, Controls};
use crate::i18n::tr;
use crate::menu_shell::{self, Choix};
use crate::pile::{Etat, Pile};
use crate::render::{Canvas, Image, Text};
use crate::trayhost::{self, TrayIcon};
use crate::{appid, ecrans, media, reglages, stash, widgets, Surface};

type R4 = (f32, f32, f32, f32);

const WM_CONTROLES: u32 = WM_APP + 1;
/// Le dossier montré a changé, ou ses icônes arrivent.
const WM_DOSSIER: u32 = WM_APP + 2;
const COLS: usize = 6;
const LUMIERE: usize = 1000;
/// Minuterie qui surveille le menu d'une icône.
const SURVEILLER: usize = 2;
/// Fichier ouvert : le panneau reste un instant, il reçoit le second clic d'un double-clic
/// (sinon c'est la fenêtre derrière qui le prend).
const PARTIR: usize = 3;
/// Panneau d'un dossier : une case, l'en-tête, le bas.
const CASE: f32 = 92.0;
const TETE: f32 = 54.0;
const PIED: f32 = 46.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Genre {
    Icones,
    Volume,
    Reseau,
    Agenda,
    Dossier,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Icone(usize),
    /// Fichier ou dossier du dossier montré.
    Element(usize),
    /// Revenir au dossier d'avant.
    Retour,
    Tri,
    /// Couper / remettre le son : 0 = général, n = appli n-1.
    Muet(usize),
    Wifi,
    Bluetooth,
    Sombre,
    Mois(i32),
    Lien(u8),
}

/// Le menu qu'une appli ouvre après un clic droit sur son icône : le panneau reste là en
/// attendant le choix.
#[derive(Clone, Copy)]
struct Menu {
    pid: u32,
    clic: Instant,
    /// Dernière fois où on l'a vu ouvert.
    vu: Option<Instant>,
}

struct Panneau {
    hwnd: HWND,
    genre: Genre,
    s: f32,
    canvas: Canvas,
    surface: Surface,
    text: Text,
    bold: Text,
    glyphes: Text,
    ancre: (i32, i32),
    pos: (i32, i32),
    zones: Vec<(R4, Act)>,
    /// Curseurs : (numéro, piste). 0 = général, n = appli n-1, LUMIERE = luminosité.
    pistes: Vec<(usize, R4)>,
    tire: Option<usize>,
    survol: Option<Act>,
    icones: Vec<TrayIcon>,
    general: (f32, bool),
    applis: Vec<(media::Appli, String, Option<Arc<Image>>)>,
    controles: Controls,
    reseau: String,
    mois: i32,
    menu: Option<Menu>,
    pile: Option<Pile>,
    /// Bouton enfoncé sur un élément du dossier : clic, ou fichier qu'on emporte ailleurs.
    appui: Option<(usize, f32, f32)>,
    /// Menu de Windows ouvert, ou fichier en train d'être glissé : le panneau reste là.
    occupe: bool,
}

thread_local! {
    static P: RefCell<Option<Panneau>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Panneau) -> R) -> Option<R> {
    P.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Ouvre le panneau à côté du point (`ax`, `ay`), ou le ferme s'il est déjà là.
pub fn basculer(genre: Genre, ax: i32, ay: i32) {
    let avant = with(|p| (p.genre, p.ancre));
    fermer();
    if avant.is_some_and(|(g, a)| g == genre && (a.0 - ax).abs() < 60 && (a.1 - ay).abs() < 60) {
        return;
    }
    ouvrir(genre, ax, ay, |_| None);
}

/// Montre le contenu d'un dossier du dock, ou le referme. `cle` : son nom dans les réglages.
pub fn basculer_dossier(dossier: &Path, cle: &str, nom: &str, ax: i32, ay: i32) {
    let avant = with(|p| p.pile.as_ref().map(|d| (d.racine.clone(), p.ancre))).flatten();
    fermer();
    // (La loupe déplace un peu l'icône : son dossier et son écran suffisent à la reconnaître.)
    if avant.is_some_and(|(d, a)| d == dossier && (a.0 - ax).abs() < 200 && (a.1 - ay).abs() < 200) {
        return;
    }
    ouvrir(Genre::Dossier, ax, ay, |h| Some(Pile::nouvelle(dossier.to_path_buf(), cle, nom, h, WM_DOSSIER)));
}

fn ouvrir(genre: Genre, ax: i32, ay: i32, pile: impl FnOnce(HWND) -> Option<Pile>) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskPanneau"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskPanneau"), w!(""), WS_POPUP, ax, ay, 1, 1, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        let hmon = MonitorFromPoint(POINT { x: ax, y: ay }, MONITOR_DEFAULTTONEAREST);
        let s = ecrans::tous().into_iter().find(|e| e.hmon == hmon).map(|e| e.echelle).unwrap_or(1.0);
        let mut p = Panneau::nouveau(hwnd, genre, s, (ax, ay));
        p.pile = pile(hwnd);
        P.with(|g| *g.borrow_mut() = Some(p));
        if genre == Genre::Reseau {
            extras::controls_refresh(hwnd, WM_CONTROLES);
        }
        actualiser();
        let _ = ShowWindow(hwnd, SW_SHOW);
        crate::dock::activate(hwnd);
        SetTimer(hwnd, 1, 1000, None);
    }
}

pub fn ouvert() -> bool {
    P.with(|p| p.try_borrow().map(|p| p.is_some()).unwrap_or(true))
}

pub fn fermer() {
    if let Some(h) = P.with(|p| p.try_borrow_mut().ok().and_then(|mut p| p.take().map(|p| p.hwnd))) {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

/// Relit ce que montre le panneau ouvert, et le redessine.
pub fn actualiser() {
    with(|p| {
        match p.genre {
            Genre::Icones => p.icones = trayhost::icons(),
            Genre::Volume => p.lire_sons(),
            Genre::Reseau => p.reseau = nom_du_reseau(),
            Genre::Agenda | Genre::Dossier => {}
        }
        p.dessiner();
    });
}

/// Nom de la connexion Internet utilisée (Wi-Fi ou câble), vide si hors ligne.
fn nom_du_reseau() -> String {
    use windows::Networking::Connectivity::NetworkInformation;
    NetworkInformation::GetInternetConnectionProfile().and_then(|p| p.ProfileName()).map(|n| n.to_string()).unwrap_or_default()
}

impl Panneau {
    fn nouveau(hwnd: HWND, genre: Genre, s: f32, ancre: (i32, i32)) -> Self {
        Self {
            hwnd,
            genre,
            s,
            canvas: Canvas::new(1, 1),
            surface: unsafe { Surface::new(1, 1) },
            text: Text::new(),
            bold: Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]),
            glyphes: Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]),
            ancre,
            pos: ancre,
            zones: Vec::new(),
            pistes: Vec::new(),
            tire: None,
            survol: None,
            icones: Vec::new(),
            general: (0.0, false),
            applis: Vec::new(),
            controles: extras::controls(),
            reseau: String::new(),
            mois: 0,
            menu: None,
            pile: None,
            appui: None,
            occupe: false,
        }
    }

    fn lire_sons(&mut self) {
        self.general = media::volume().unwrap_or((0.0, false));
        let avant = std::mem::take(&mut self.applis);
        self.applis = media::applis()
            .into_iter()
            .take(8)
            .map(|a| match avant.iter().find(|x| x.0.exe == a.exe) {
                Some(x) => (a, x.1.clone(), x.2.clone()),
                None if a.exe.is_empty() => (a, tr("Sons du système", "System sounds").into(), None),
                None => {
                    let path = PathBuf::from(&a.exe);
                    let icone = stash::load_item(path.clone()).icon.map(Arc::new);
                    (a, appid::display_name(&path), icone)
                }
            })
            .collect();
    }

    fn texte(&mut self, gras: bool, x: f32, y: f32, t: &str, px: f32, op: f32) {
        let all = |_: i32, _: i32| true;
        let f = if gras { &mut self.bold } else { &mut self.text };
        f.draw(&mut self.canvas, x, y, t, px, [240, 240, 245], op, &all);
    }

    fn glyphe(&mut self, ch: char, cx: f32, cy: f32, px: f32, op: f32) {
        let g = ch.to_string();
        let w = self.glyphes.measure(&g, px);
        let asc = self.glyphes.ascent(px);
        let all = |_: i32, _: i32| true;
        self.glyphes.draw(&mut self.canvas, cx - w / 2.0, cy - asc + px / 2.0, &g, px, [240, 240, 245], op, &all);
    }

    fn curseur(&mut self, n: usize, x: f32, cy: f32, w: f32, v: f32, pale: bool) {
        let s = self.s;
        let v = v.clamp(0.0, 1.0);
        let coul = if pale { [150, 150, 158] } else { reglages::accent() };
        self.canvas.fill_round_rect(x, cy - 2.5 * s, w, 5.0 * s, 2.5 * s, [255, 255, 255], 0.2);
        self.canvas.fill_round_rect(x, cy - 2.5 * s, w * v, 5.0 * s, 2.5 * s, coul, 1.0);
        let r = 7.0 * s;
        self.canvas.fill_round_rect(x + w * v - r, cy - r, r * 2.0, r * 2.0, r, [255, 255, 255], 1.0);
        self.pistes.push((n, (x, cy - 14.0 * s, w, 28.0 * s)));
    }

    /// Ligne cliquable (lien) en bas d'un panneau.
    fn lien(&mut self, n: u8, y: f32, w: f32, t: &str) {
        let s = self.s;
        let r = (10.0 * s, y, w - 20.0 * s, 30.0 * s);
        let op = if self.survol == Some(Act::Lien(n)) { 0.16 } else { 0.07 };
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * s, [255, 255, 255], op);
        let tw = self.text.measure(t, 12.0 * s);
        self.texte(false, r.0 + (r.2 - tw) / 2.0, y + 7.0 * s, t, 12.0 * s, 0.92);
        self.zones.push((r, Act::Lien(n)));
    }

    fn dessiner(&mut self) {
        let s = self.s;
        let (w, h) = match self.genre {
            Genre::Icones => {
                let n = self.icones.len();
                let (c, l) = (n.clamp(1, COLS) as f32, n.div_ceil(COLS).max(1) as f32);
                ((c * 40.0 + 20.0).max(190.0), l * 40.0 + 46.0)
            }
            Genre::Volume => (330.0, 124.0 + if self.applis.is_empty() { 0.0 } else { 34.0 + self.applis.len() as f32 * 44.0 }),
            Genre::Reseau => (330.0, if self.controles.brightness.is_some() { 212.0 } else { 172.0 }),
            Genre::Agenda => (320.0, 452.0),
            Genre::Dossier => {
                let m = self.moniteur();
                let libre = match config::get().dock_cote {
                    DockCote::Bas => self.ancre.1 - m.top,
                    DockCote::Haut => m.bottom - self.ancre.1,
                    _ => m.bottom - m.top,
                } as f32 / s - TETE - PIED - 18.0;
                self.pile.as_mut().map(|d| {
                    d.limiter(((libre / CASE) as usize).min(5));
                    (d.cols as f32 * CASE + 20.0, d.lignes as f32 * CASE + TETE + PIED)
                }).unwrap_or((300.0, 100.0))
            }
        };
        let (w, h) = ((w * s) as i32, (h * s) as i32);
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
        let (wf, hf) = (w as f32, h as f32);
        self.canvas.px.fill(0);
        self.canvas.fill_round_rect(0.0, 0.0, wf, hf, 13.0 * s, [255, 255, 255], 0.16);
        self.canvas.fill_round_rect(1.0, 1.0, wf - 2.0, hf - 2.0, 12.0 * s, [26, 26, 32], 0.97);
        self.zones.clear();
        self.pistes.clear();
        match self.genre {
            Genre::Icones => self.page_icones(wf, hf),
            Genre::Volume => self.page_volume(wf, hf),
            Genre::Reseau => self.page_reseau(wf, hf),
            Genre::Agenda => self.page_agenda(wf, hf),
            Genre::Dossier => {
                if let Some(d) = self.pile.take() {
                    self.page_dossier(&d, wf, hf);
                    self.pile = Some(d);
                }
            }
        }
        self.pos = ecrans::pres_du_dock(config::get().dock_cote, self.ancre, w, h, &self.moniteur(), (10.0 * s) as i32);
        self.presenter();
    }

    /// L'écran du bouton.
    fn moniteur(&self) -> RECT {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: self.ancre.0, y: self.ancre.1 }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(hmon, &mut mi);
            mi.rcMonitor
        }
    }

    /// Le contenu d'un dossier : son nom et son tri en haut, les fichiers en grille.
    fn page_dossier(&mut self, d: &Pile, wf: f32, hf: f32) {
        let s = self.s;
        let all = |_: i32, _: i32| true;
        let survole = |a: Act| self.survol == Some(a);
        let (chaud, retour_chaud) = (survole(Act::Tri), survole(Act::Retour));
        // Le tri, à droite : un clic passe à l'autre.
        let tri = if d.par_date() { tr("Récents", "Recent") } else { tr("Par nom", "By name") };
        let tw = self.text.measure(tri, 11.5 * s);
        let r = (wf - tw - 44.0 * s, 13.0 * s, tw + 34.0 * s, 26.0 * s);
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 7.0 * s, [255, 255, 255], if chaud { 0.16 } else { 0.07 });
        self.glyphe('\u{E8CB}', r.0 + 14.0 * s, r.1 + r.3 / 2.0, 11.0 * s, 0.85);
        self.texte(false, r.0 + 24.0 * s, r.1 + 5.5 * s, tri, 11.5 * s, 0.9);
        self.zones.push((r, Act::Tri));
        let mut x = 16.0 * s;
        if d.dans_un_sous_dossier() {
            let b = (10.0 * s, 13.0 * s, 28.0 * s, 26.0 * s);
            self.canvas.fill_round_rect(b.0, b.1, b.2, b.3, 7.0 * s, [255, 255, 255], if retour_chaud { 0.16 } else { 0.07 });
            self.glyphe('\u{E72B}', b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, 12.0 * s, 0.95);
            self.zones.push((b, Act::Retour));
            x = 48.0 * s;
        }
        let place = r.0 - x - 10.0 * s;
        let titre = raccourcir(&mut self.bold, &d.titre(), 13.0 * s, place);
        self.texte(true, x, 10.0 * s, &titre, 13.0 * s, 1.0);
        // Sous le nom : le nom entier du fichier survolé, sinon combien il y en a.
        let vise = match self.survol {
            Some(Act::Element(i)) => d.elements.get(i),
            _ => d.choix.and_then(|i| d.elements.get(i)),
        };
        let sous = match (vise, d.total) {
            (Some(e), _) => e.nom.clone(),
            (None, 0) => String::new(),
            (None, 1) => tr("1 élément", "1 item").into(),
            (None, n) if n > d.elements.len() => format!("{} {} {} {n}", tr("Les", "First"), d.elements.len(), tr("premiers sur", "of")),
            (None, n) => format!("{n} {}", tr("éléments", "items")),
        };
        let sous = raccourcir(&mut self.text, &sous, 11.5 * s, place);
        self.texte(false, x, 29.0 * s, &sous, 11.5 * s, 0.6);

        let vide = match d.etat {
            Etat::Lecture => tr("Lecture du dossier…", "Reading the folder…"),
            Etat::Introuvable => tr("Ce dossier est introuvable.", "This folder cannot be found."),
            Etat::Refuse => tr("Windows refuse l'accès à ce dossier.", "Windows denies access to this folder."),
            Etat::Pret if d.elements.is_empty() => tr("Ce dossier est vide.", "This folder is empty."),
            Etat::Pret => "",
        };
        if !vide.is_empty() {
            let lw = self.text.measure(vide, 12.0 * s);
            self.texte(false, (wf - lw) / 2.0, (TETE - 8.0) * s + (hf - (TETE + PIED) * s) / 2.0, vide, 12.0 * s, 0.75);
        }
        let case = CASE * s;
        let visibles = d.visibles();
        for (k, i) in visibles.clone().enumerate() {
            let e = &d.elements[i];
            let (x, y) = (10.0 * s + (k % d.cols) as f32 * case, TETE * s + (k / d.cols) as f32 * case);
            if self.survol == Some(Act::Element(i)) || d.choix == Some(i) {
                self.canvas.fill_round_rect(x + 2.0 * s, y + 2.0 * s, case - 4.0 * s, case - 4.0 * s, 8.0 * s, [255, 255, 255], 0.12);
            }
            let t = 40.0 * s;
            match d.icone(e) {
                Some(img) => self.canvas.draw_image(&img, (x + (case - t) / 2.0) as i32, (y + 9.0 * s) as i32, t as i32, 1.0, &all),
                None => self.glyphe(if e.dossier { '\u{E8B7}' } else { '\u{E8A5}' }, x + case / 2.0, y + 29.0 * s, 26.0 * s, 0.35),
            }
            let fs = 11.0 * s;
            for (n, l) in self.text.wrap2(&e.nom, fs, case - 12.0 * s).iter().enumerate() {
                let lw = self.text.measure(l, fs);
                self.texte(false, x + (case - lw) / 2.0, y + (54.0 + n as f32 * 14.0) * s, l, fs, 0.95);
            }
            self.zones.push(((x, y, case, case), Act::Element(i)));
        }
        if d.defilable() {
            // Où on en est dans la liste.
            let (y, h) = (TETE * s + 4.0 * s, d.lignes as f32 * case - 8.0 * s);
            let lignes = d.elements.len().div_ceil(d.cols) as f32;
            self.canvas.fill_round_rect(wf - 7.0 * s, y + h * d.debut as f32 / lignes, 3.0 * s, h * d.lignes as f32 / lignes, 1.5 * s, [255, 255, 255], 0.35);
        }
        self.lien(4, hf - 38.0 * s, wf, tr("Ouvrir dans l'Explorateur", "Open in File Explorer"));
    }

    fn page_icones(&mut self, wf: f32, hf: f32) {
        let s = self.s;
        let cell = 40.0 * s;
        let n = self.icones.len();
        let gx = (wf - n.clamp(1, COLS) as f32 * cell) / 2.0;
        let all = |_: i32, _: i32| true;
        for i in 0..n {
            let (x, y) = (gx + (i % COLS) as f32 * cell, 10.0 * s + (i / COLS) as f32 * cell);
            if self.survol == Some(Act::Icone(i)) {
                self.canvas.fill_round_rect(x + 2.0 * s, y + 2.0 * s, cell - 4.0 * s, cell - 4.0 * s, 7.0 * s, [255, 255, 255], 0.14);
            }
            if let Some(img) = &self.icones[i].icon {
                let t = 22.0 * s;
                self.canvas.draw_image(img, (x + (cell - t) / 2.0) as i32, (y + (cell - t) / 2.0) as i32, t as i32, 1.0, &all);
            }
            self.zones.push(((x, y, cell, cell), Act::Icone(i)));
        }
        let ligne = match self.survol {
            Some(Act::Icone(i)) if i < n => self.icones[i].tip.lines().next().unwrap_or("").to_string(),
            _ if n == 0 => tr("Aucune icône pour l'instant.", "No icons yet.").into(),
            _ => tr("Clic : ouvrir · clic droit : menu", "Click: open · right-click: menu").into(),
        };
        let fs = 11.5 * s;
        let l = raccourcir(&mut self.text, &ligne, fs, wf - 20.0 * s);
        let tw = self.text.measure(&l, fs);
        self.texte(false, (wf - tw) / 2.0, hf - 25.0 * s, &l, fs, 0.8);
    }

    /// Une ligne du mélangeur : bouton muet, curseur, pourcentage.
    fn ligne_son(&mut self, n: usize, cy: f32, wf: f32, v: f32, muet: bool) {
        let s = self.s;
        let r = (10.0 * s, cy - 15.0 * s, 30.0 * s, 30.0 * s);
        if self.survol == Some(Act::Muet(n)) {
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 7.0 * s, [255, 255, 255], 0.14);
        }
        self.zones.push((r, Act::Muet(n)));
        self.curseur(n, 52.0 * s, cy, wf - 112.0 * s, v, muet);
        let t = format!("{:.0}", v * 100.0);
        let tw = self.text.measure(&t, 12.0 * s);
        self.texte(false, wf - 16.0 * s - tw, cy - 8.0 * s, &t, 12.0 * s, 0.85);
    }

    fn page_volume(&mut self, wf: f32, hf: f32) {
        let s = self.s;
        let (v, muet) = self.general;
        self.texte(true, 16.0 * s, 12.0 * s, "Volume", 13.0 * s, 1.0);
        let cy = 52.0 * s;
        self.ligne_son(0, cy, wf, v, muet);
        self.glyphe(if muet { '\u{E74F}' } else { '\u{E767}' }, 25.0 * s, cy, 16.0 * s, 1.0);
        let mut y = 78.0 * s;
        if !self.applis.is_empty() {
            self.canvas.fill_round_rect(14.0 * s, y, wf - 28.0 * s, 1.0, 0.0, [255, 255, 255], 0.14);
            self.texte(false, 16.0 * s, y + 8.0 * s, tr("Par appli", "Per app"), 11.5 * s, 0.6);
            y += 30.0 * s;
        }
        let all = |_: i32, _: i32| true;
        for (i, (a, nom, icone)) in self.applis.clone().iter().enumerate() {
            let cy = y + 29.0 * s;
            let n = raccourcir(&mut self.text, nom, 11.5 * s, wf - 112.0 * s);
            self.texte(false, 52.0 * s, y, &n, 11.5 * s, 0.75);
            self.ligne_son(i + 1, cy, wf, a.volume, a.muet);
            let op = if a.muet { 0.4 } else { 1.0 };
            match icone {
                Some(img) => self.canvas.draw_image(img, (14.0 * s) as i32, (cy - 11.0 * s) as i32, (22.0 * s) as i32, op, &all),
                None => self.glyphe('\u{E770}', 25.0 * s, cy, 16.0 * s, op),
            }
            y += 44.0 * s;
        }
        self.lien(1, hf - 38.0 * s, wf, tr("Paramètres du son", "Sound settings"));
    }

    fn page_reseau(&mut self, wf: f32, hf: f32) {
        let s = self.s;
        let en_ligne = !self.reseau.is_empty();
        let titre = if en_ligne { self.reseau.clone() } else { tr("Hors ligne", "Offline").to_string() };
        let t = raccourcir(&mut self.bold, &titre, 13.0 * s, wf - 32.0 * s);
        self.texte(true, 16.0 * s, 12.0 * s, &t, 13.0 * s, 1.0);
        let sous = if en_ligne { tr("Connecté à Internet", "Connected to the Internet") } else { tr("Pas d'accès à Internet", "No Internet access") };
        self.texte(false, 16.0 * s, 31.0 * s, sous, 11.5 * s, 0.6);
        let c = self.controles;
        let tuiles = [
            (Act::Wifi, '\u{E701}', "Wi-Fi", c.wifi),
            (Act::Bluetooth, '\u{E702}', "Bluetooth", c.bluetooth),
            (Act::Sombre, '\u{E708}', tr("Sombre", "Dark"), Some(extras::dark_mode())),
        ];
        let tw = (wf - 36.0 * s) / 3.0;
        for (i, (act, ic, nom, etat)) in tuiles.into_iter().enumerate() {
            let r = (10.0 * s + i as f32 * (tw + 8.0 * s), 56.0 * s, tw, 62.0 * s);
            // Absent de ce PC (pas de Wi-Fi...) : pâle, et non cliquable.
            let op = if etat.is_none() { 0.35 } else { 1.0 };
            if etat == Some(true) {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 10.0 * s, reglages::accent(), 0.95);
            } else {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 10.0 * s, [255, 255, 255], if self.survol == Some(act) { 0.18 } else { 0.09 });
            }
            self.glyphe(ic, r.0 + tw / 2.0, r.1 + 22.0 * s, 18.0 * s, op);
            let lw = self.text.measure(nom, 11.5 * s);
            self.texte(false, r.0 + (tw - lw) / 2.0, r.1 + 38.0 * s, nom, 11.5 * s, op);
            if etat.is_some() {
                self.zones.push((r, act));
            }
        }
        if let Some(b) = c.brightness {
            let cy = 146.0 * s;
            self.glyphe('\u{E706}', 25.0 * s, cy, 16.0 * s, 0.95);
            self.curseur(LUMIERE, 52.0 * s, cy, wf - 72.0 * s, b as f32 / 100.0, false);
        }
        self.lien(2, hf - 38.0 * s, wf, tr("Réseau et Internet", "Network and Internet"));
    }

    fn page_agenda(&mut self, wf: f32, hf: f32) {
        let s = self.s;
        let t = unsafe { GetLocalTime() };
        self.texte(true, 14.0 * s, 8.0 * s, &format!("{:02}:{:02}", t.wHour, t.wMinute), 30.0 * s, 1.0);
        let haut = 52.0 * s;
        let mut c = Canvas::new(wf as i32, (hf - haut - 44.0 * s) as i32);
        let survol = match self.survol {
            Some(Act::Mois(m)) => Some(m),
            _ => None,
        };
        let zones = widgets::dessiner_calendrier(&mut c, &mut self.text, &mut self.bold, &mut self.glyphes, s, [240, 240, 245], true, self.mois, survol);
        for y in 0..c.h {
            for x in 0..c.w {
                self.canvas.blend_premul(x, y + haut as i32, c.px[(y * c.w + x) as usize], 1.0);
            }
        }
        self.zones.extend(zones.into_iter().map(|(r, m)| ((r.0, r.1 + haut, r.2, r.3), Act::Mois(m))));
        self.lien(3, hf - 38.0 * s, wf, tr("Notifications", "Notifications"));
    }

    fn presenter(&mut self) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        unsafe {
            if self.surface.bits.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let screen = GetDC(HWND::default());
            let dst = POINT { x: self.pos.0, y: self.pos.1 };
            let src = POINT { x: 0, y: 0 };
            let sz = SIZE { cx: w, cy: h };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, screen, Some(&dst), Some(&sz), self.surface.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            ReleaseDC(HWND::default(), screen);
        }
    }

    fn sous(&self, x: f32, y: f32) -> Option<(Act, R4)> {
        self.zones.iter().find(|(r, _)| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3).map(|(r, a)| (*a, *r))
    }

    fn piste_sous(&self, x: f32, y: f32) -> Option<usize> {
        let m = 9.0 * self.s;
        self.pistes.iter().find(|(_, r)| x >= r.0 - m && x < r.0 + r.2 + m && y >= r.1 && y < r.1 + r.3).map(|p| p.0)
    }

    fn valeur(&self, n: usize) -> f32 {
        match n {
            0 => self.general.0,
            LUMIERE => self.controles.brightness.unwrap_or(0) as f32 / 100.0,
            n => self.applis.get(n - 1).map(|a| a.0.volume).unwrap_or(0.0),
        }
    }

    fn regler(&mut self, n: usize, v: f32) {
        let v = v.clamp(0.0, 1.0);
        match n {
            0 => {
                media::set_volume(v);
                self.general = (v, false);
            }
            LUMIERE => {
                let b = (v * 100.0).round() as u32;
                self.controles.brightness = Some(b);
                extras::brightness_set(b);
            }
            n => {
                if let Some(a) = self.applis.get_mut(n - 1) {
                    media::regler_appli(&a.0.exe, Some(v), false);
                    (a.0.volume, a.0.muet) = (v, false);
                }
            }
        }
        self.dessiner();
    }

    fn tirer(&mut self, n: usize, x: f32) {
        if let Some(r) = self.pistes.iter().find(|p| p.0 == n).map(|p| p.1) {
            self.regler(n, (x - r.0) / r.2);
        }
    }
}

/// Un menu de ce programme est-il à l'écran ?
unsafe fn menu_visible(pid: u32) -> bool {
    let a_lui = |h: HWND| {
        let mut p = 0u32;
        GetWindowThreadProcessId(h, Some(&mut p));
        p == pid
    };
    // Les menus classiques de Windows.
    let mut h = HWND::default();
    while let Ok(n) = FindWindowExW(HWND::default(), h, w!("#32768"), PCWSTR::null()) {
        if IsWindowVisible(n).as_bool() && a_lui(n) {
            return true;
        }
        h = n;
    }
    // Les applis qui dessinent leur propre menu : une petite fenêtre sans barre de titre,
    // devant et au-dessus des autres (pas leur fenêtre principale).
    let fg = GetForegroundWindow();
    if fg.is_invalid() || !a_lui(fg) || !IsWindowVisible(fg).as_bool() || GetWindowLongW(fg, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 {
        return false;
    }
    let mut cls = [0u16; 32];
    let n = GetClassNameW(fg, &mut cls).max(0) as usize;
    let c = String::from_utf16_lossy(&cls[..n]);
    let mut r = RECT::default();
    let _ = GetWindowRect(fg, &mut r);
    let (l, h) = (r.right - r.left, r.bottom - r.top);
    let flottante = GetWindowLongW(fg, GWL_EXSTYLE) as u32 & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) != 0;
    flottante && (20..800).contains(&l) && (20..1000).contains(&h) && c != "Progman" && c != "WorkerW" && !c.starts_with("Ferrisdesk")
}

/// Le menu de l'icône est-il encore ouvert ? Une fois refermé, le panneau se ferme aussi,
/// sauf si on vient de cliquer dedans.
unsafe fn surveiller(hwnd: HWND) {
    let Some(mut m) = with(|p| p.menu).flatten() else {
        let _ = KillTimer(hwnd, SURVEILLER);
        return;
    };
    if menu_visible(m.pid) {
        m.vu = Some(Instant::now());
        with(|p| p.menu = Some(m));
        return;
    }
    let fini = match m.vu {
        Some(t) => t.elapsed().as_millis() > 200,
        None => m.clic.elapsed().as_millis() > 1500, // l'appli n'a rien ouvert
    };
    if fini {
        let _ = KillTimer(hwnd, SURVEILLER);
        with(|p| p.menu = None);
        if GetForegroundWindow() != hwnd {
            fermer();
        }
    }
}

/// Un clic sur un élément du dossier : on y entre, ou on l'ouvre.
fn ouvrir_element(i: usize) {
    let e = with(|p| {
        let d = p.pile.as_mut()?;
        let e = d.elements.get(i)?.clone();
        if e.dossier {
            d.entrer(e.chemin.clone());
            p.survol = None;
            p.dessiner();
        }
        Some(e)
    })
    .flatten();
    if let Some(e) = e.filter(|e| !e.dossier) {
        stash::open(&e.chemin);
        if let Some(h) = with(|p| p.hwnd) {
            unsafe { SetTimer(h, PARTIR, 350, None) };
        }
    }
}

/// Le menu de Windows d'un fichier du dossier.
fn menu_element(hwnd: HWND, i: usize) {
    let Some(chemin) = with(|p| p.pile.as_ref().and_then(|d| d.elements.get(i)).map(|e| e.chemin.clone())).flatten() else { return };
    with(|p| p.occupe = true);
    let choix = menu_shell::montrer(&chemin, &[(1, tr("Afficher dans l'Explorateur", "Show in File Explorer"))], false);
    if let Choix::Notre(_) = choix {
        fermer();
        stash::reveal(&chemin);
        return;
    }
    relacher(hwnd);
}

/// Après un menu ou un glissement : le dossier a pu changer, et le panneau se ferme si une
/// autre appli est passée devant entre-temps.
fn relacher(hwnd: HWND) {
    if with(|p| p.hwnd) != Some(hwnd) {
        return;
    }
    with(|p| {
        p.occupe = false;
        if let Some(d) = &mut p.pile {
            d.relire();
        }
        p.dessiner();
    });
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    if pid == std::process::id() || pid == 0 {
        crate::dock::activate(hwnd);
    } else {
        fermer();
    }
}

/// Le fichier sous le bouton enfoncé, une fois que la souris s'en éloigne.
fn a_emporter(x: f32, y: f32) -> Option<PathBuf> {
    with(|p| {
        let (i, x0, y0) = p.appui?;
        if (x - x0).abs().max((y - y0).abs()) < 6.0 * p.s {
            return None;
        }
        p.appui = None;
        let e = p.pile.as_ref()?.elements.get(i)?.chemin.clone();
        p.occupe = true;
        Some(e)
    })
    .flatten()
}

fn dans_le_dossier(f: impl FnOnce(&mut Pile)) {
    with(|p| {
        if let Some(d) = &mut p.pile {
            f(d);
        }
        p.survol = None;
        p.dessiner();
    });
}

fn agir(a: Act) {
    match a {
        Act::Icone(_) => {}
        Act::Element(i) => ouvrir_element(i),
        Act::Retour => dans_le_dossier(|d| {
            d.retour();
        }),
        Act::Tri => dans_le_dossier(Pile::changer_tri),
        Act::Muet(n) => {
            with(|p| {
                if n == 0 {
                    media::toggle_mute();
                } else if let Some(a) = p.applis.get(n - 1) {
                    media::regler_appli(&a.0.exe, None, !a.0.muet);
                }
            });
            actualiser();
        }
        Act::Wifi | Act::Bluetooth => {
            if let Some(h) = with(|p| p.hwnd) {
                extras::toggle_radio(a == Act::Wifi, h, WM_CONTROLES);
            }
        }
        Act::Sombre => {
            extras::toggle_dark_mode();
            actualiser();
        }
        Act::Mois(m) => {
            with(|p| {
                p.mois = if m == 0 { 0 } else { p.mois + m };
                p.dessiner();
            });
        }
        Act::Lien(n) => {
            let dossier = with(|p| p.pile.as_ref().map(|d| d.dossier.clone())).flatten();
            fermer();
            match n {
                4 => {
                    if let Some(d) = dossier {
                        stash::open(&d);
                    }
                }
                1 => extras::open_uri(w!("ms-settings:sound")),
                2 => extras::open_uri(w!("ms-settings:network")),
                // Dans l'îlot ; sans lui, le panneau de Windows (Win + N).
                _ if crate::ilot::ouvrir_notifs() => {}
                _ => extras::keys(&[0x5B, b'N' as u16]),
            }
        }
    }
}

fn point(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                // Clic ailleurs : le panneau se ferme (après le message en cours). Si c'est le
                // menu d'une icône qui passe devant, il attend (voir `surveiller`).
                if with(|p| p.menu.is_some() || p.occupe) != Some(true) {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if with(|p| p.hwnd) == Some(hwnd) {
                    fermer();
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == SURVEILLER => {
                surveiller(hwnd);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == PARTIR => {
                fermer();
                LRESULT(0)
            }
            WM_DOSSIER => {
                with(|p| {
                    if let Some(d) = &mut p.pile {
                        d.nouvelles();
                    }
                    p.dessiner();
                });
                LRESULT(0)
            }
            WM_TIMER => {
                if with(|p| p.tire.is_none() && p.pile.is_none()) == Some(true) {
                    actualiser();
                }
                LRESULT(0)
            }
            WM_CONTROLES => {
                with(|p| {
                    p.controles = extras::controls();
                    p.dessiner();
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point(lp);
                if wp.0 & 1 == 0 {
                    with(|p| p.appui = None);
                } else if let Some(f) = a_emporter(x, y) {
                    stash::drag_out(hwnd, &[f]);
                    relacher(hwnd);
                    return LRESULT(0);
                }
                with(|p| {
                    if let Some(n) = p.tire {
                        p.tirer(n, x);
                        return;
                    }
                    let v = p.sous(x, y).map(|z| z.0);
                    if v != p.survol {
                        p.survol = v;
                        if let Some(d) = &mut p.pile {
                            d.choix = None;
                        }
                        p.dessiner();
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if with(|p| p.piste_sous(point(lp).0, point(lp).1).is_some()) == Some(true) => {
                let (x, y) = point(lp);
                SetCapture(hwnd);
                with(|p| {
                    p.tire = p.piste_sous(x, y);
                    if let Some(n) = p.tire {
                        p.tirer(n, x);
                    }
                });
                LRESULT(0)
            }
            // (Pas au second appui d'un double-clic : le premier a déjà ouvert, et la grille n'est plus la même.)
            WM_LBUTTONDOWN if with(|p| p.pile.is_some()) == Some(true) => {
                let (x, y) = point(lp);
                with(|p| {
                    p.appui = match p.sous(x, y) {
                        Some((Act::Element(i), _)) => Some((i, x, y)),
                        _ => None,
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_LBUTTONDBLCLK => {
                if with(|p| p.tire.take().is_some()) == Some(true) {
                    let _ = ReleaseCapture();
                    return LRESULT(0);
                }
                let (x, y) = point(lp);
                match with(|p| p.sous(x, y)).flatten() {
                    Some((Act::Icone(i), r)) => {
                        let cible = with(|p| p.icones.get(i).cloned().map(|ic| (ic, p.pos.0 + (r.0 + r.2 / 2.0) as i32, p.pos.1 + (r.1 + r.3 / 2.0) as i32))).flatten();
                        if let Some((ic, sx, sy)) = cible {
                            let droit = msg == WM_RBUTTONUP;
                            if droit {
                                let mut pid = 0u32;
                                GetWindowThreadProcessId(ic.owner, Some(&mut pid));
                                with(|p| p.menu = Some(Menu { pid, clic: Instant::now(), vu: None }));
                                SetTimer(hwnd, SURVEILLER, 60, None);
                            }
                            trayhost::click(&ic, droit, msg == WM_LBUTTONDBLCLK, sx, sy);
                            if !droit {
                                fermer();
                            }
                        }
                    }
                    // Le même élément à l'appui et au relâchement : la grille a pu changer entre-temps.
                    Some((Act::Element(i), _)) if msg == WM_LBUTTONUP => {
                        if with(|p| p.appui.take()).flatten().is_some_and(|a| a.0 == i) {
                            ouvrir_element(i);
                        }
                    }
                    Some((Act::Element(i), _)) if msg == WM_RBUTTONUP => menu_element(hwnd, i),
                    Some((a, _)) if msg == WM_LBUTTONUP => agir(a),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                let cran = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                with(|q| match q.genre {
                    Genre::Agenda => {
                        q.mois -= cran.signum() as i32;
                        q.dessiner();
                    }
                    Genre::Volume | Genre::Reseau => {
                        // Sur un curseur : celui-là ; ailleurs dans le panneau du volume : le général.
                        let n = q.piste_sous(p.x as f32, p.y as f32).or((q.genre == Genre::Volume).then_some(0));
                        if let Some(n) = n {
                            let v = q.valeur(n) + cran * 0.02;
                            q.regler(n, v);
                        }
                    }
                    Genre::Dossier => {
                        if let Some(d) = &mut q.pile {
                            d.defiler(-cran.signum() as i32);
                        }
                        q.dessiner();
                        let v = q.sous(p.x as f32, p.y as f32).map(|z| z.0);
                        if v != q.survol {
                            q.survol = v;
                            q.dessiner();
                        }
                    }
                    Genre::Icones => {}
                });
                LRESULT(0)
            }
            WM_KEYDOWN if with(|p| p.pile.is_some()) == Some(true) && wp.0 as u16 != VK_ESCAPE.0 => {
                match VIRTUAL_KEY(wp.0 as u16) {
                    VK_LEFT => dans_le_dossier(|d| d.choisir(-1, 0)),
                    VK_RIGHT => dans_le_dossier(|d| d.choisir(1, 0)),
                    VK_UP => dans_le_dossier(|d| d.choisir(0, -1)),
                    VK_DOWN => dans_le_dossier(|d| d.choisir(0, 1)),
                    VK_BACK => agir(Act::Retour),
                    VK_RETURN => {
                        if let Some(i) = with(|p| p.pile.as_ref().and_then(|d| d.choix)).flatten() {
                            ouvrir_element(i);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
                fermer();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une « appli » dont l'icône ouvre un menu classique au clic droit.
    unsafe extern "system" fn proc_appli(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_APP + 9 && lp.0 as u32 == WM_RBUTTONUP {
            let menu = CreatePopupMenu().unwrap();
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Essai"));
            let _ = SetForegroundWindow(h);
            let _ = TrackPopupMenu(menu, TPM_RETURNCMD, 300, 300, 0, h, None);
            let _ = DestroyMenu(menu);
            return LRESULT(0);
        }
        DefWindowProcW(h, m, wp, lp)
    }

    /// Clic droit sur une icône : le panneau reste ouvert tant que le menu l'est.
    /// `cargo test --release menu_icone_reel -- --ignored --nocapture` (visible 4 s)
    #[test]
    #[ignore]
    fn menu_icone_reel() {
        use std::time::Duration;
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_appli), hInstance: hinst, lpszClassName: w!("EssaiAppli"), ..Default::default() });
            let avant = GetForegroundWindow();
            let appli = CreateWindowExW(WS_EX_TOOLWINDOW, w!("EssaiAppli"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let pomper = |ms: u128| {
                let t = Instant::now();
                while t.elapsed().as_millis() < ms {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            basculer(Genre::Icones, 500, 500);
            pomper(200);
            let (hp, x, y) = with(|p| {
                p.icones = vec![TrayIcon { owner: appli, id: 1, guid: None, callback: WM_APP + 9, version: 0, tip: "Essai".into(), hidden: false, icon: None }];
                p.dessiner();
                let r = p.zones.iter().find(|z| z.1 == Act::Icone(0)).unwrap().0;
                (p.hwnd, (r.0 + r.2 / 2.0) as isize, (r.1 + r.3 / 2.0) as isize)
            })
            .unwrap();
            // Pendant que le menu bloque ce fil, un autre regarde puis referme le menu.
            let (p, a) = (hp.0 as isize, appli.0 as isize);
            let temoin = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(2000)); // plus long que le délai de grâce
                let menu = FindWindowW(w!("#32768"), PCWSTR::null()).is_ok_and(|m| IsWindowVisible(m).as_bool());
                let panneau = IsWindowVisible(HWND(p as *mut _)).as_bool();
                let _ = PostMessageW(HWND(a as *mut _), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                (menu, panneau)
            });
            let _ = PostMessageW(hp, WM_RBUTTONUP, WPARAM(0), LPARAM(y << 16 | x));
            pomper(2600);
            let (menu, pendant) = temoin.join().unwrap();
            let apres = ouvert();
            fermer();
            let _ = DestroyWindow(appli);
            crate::dock::activate(avant);
            println!("menu ouvert : {menu}, panneau pendant le menu : {pendant}, panneau après : {apres}");
            assert_eq!((menu, pendant, apres), (true, true, false));
        }
    }

    /// Dessine chaque panneau hors écran (voir dock.rs, `rendu_dock`).
    #[test]
    #[ignore]
    fn rendu_panneaux() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        extras::controls_refresh(HWND::default(), 0);
        std::thread::sleep(std::time::Duration::from_secs(3));
        for (nom, genre) in [("volume", Genre::Volume), ("reseau", Genre::Reseau), ("agenda", Genre::Agenda)] {
            let mut p = Panneau::nouveau(HWND::default(), genre, 1.0, (400, 900));
            p.lire_sons();
            p.reseau = nom_du_reseau();
            p.dessiner();
            crate::render::enregistrer(&p.canvas, nom);
        }
    }

    /// Le panneau d'un dossier, dessiné hors écran, dans ses différents états :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_dossier -- --ignored`
    #[test]
    #[ignore]
    fn rendu_dossier() {
        use crate::pile::tests::Essai;
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let mut f: Vec<String> = (1..=34).map(|i| format!("Photo {i}.jpg")).collect();
        f.extend(["Rapport trimestriel des ventes 2026 version finale.pdf", "Notes.txt", "Budget.xlsx", "Musique.mp3", "Archive.zip"].map(String::from));
        let e = Essai::neuf("rendu", &["Vacances", "Factures"], &f.iter().map(String::as_str).collect::<Vec<_>>());
        ["Hôtel.pdf", "Billets.pdf"].iter().for_each(|n| std::fs::write(e.0.join("Vacances").join(n), "").unwrap());
        for (nom, s, sous, tri) in [("dossier", 1.0, None, false), ("sous", 1.0, Some("Vacances"), false), ("grand", 1.5, None, true), ("vide", 1.0, Some("Factures"), false), ("absent", 1.0, Some("absent"), false)] {
            let mut p = Panneau::nouveau(HWND::default(), Genre::Dossier, s, (900, 1000));
            let racine = if nom == "absent" { e.0.join("absent") } else { e.0.clone() };
            let mut d = Pile::nouvelle(racine, "essai\\", "Projets", HWND::default(), 0);
            if let (Some(x), false) = (sous, nom == "absent") {
                d.entrer(e.0.join(x));
            }
            if tri {
                d.changer_tri();
                d.defiler(1);
            }
            p.pile = Some(d);
            let t = Instant::now();
            p.dessiner();
            println!("{nom} : {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            p.survol = p.zones.iter().map(|z| z.1).find(|a| matches!(a, Act::Element(i) if p.pile.as_ref().unwrap().elements[*i].nom.starts_with("Rapport")));
            p.dessiner();
            crate::render::enregistrer(&p.canvas, nom);
            if tri {
                p.pile.as_mut().unwrap().changer_tri();
            }
        }
    }

    /// Le vrai panneau, sur un bureau invisible : clic, sous-dossier, retour,
    /// clavier, fermeture. `cargo test --release dossier_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dossier_reel() {
        use crate::pile::tests::Essai;
        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(nom: PCWSTR, a: *const std::ffi::c_void, b: *const std::ffi::c_void, c: u32, acces: u32, d: *const std::ffi::c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        std::thread::spawn(|| unsafe {
            let bureau = CreateDesktopW(w!("FerrisdeskEssaiDossier"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            assert!(bureau != 0 && SetThreadDesktop(bureau) != 0);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let e = Essai::neuf("reel", &["Sous"], &["a.txt", "b.txt"]);
            std::fs::write(e.0.join("Sous\\dedans.txt"), "").unwrap();
            let pomper = |ms: u128| {
                let t = Instant::now();
                while t.elapsed().as_millis() < ms {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            };
            let clic = |a: Act, double: bool| {
                let (h, r) = with(|p| (p.hwnd, p.zones.iter().find(|z| z.1 == a).unwrap().0)).unwrap();
                let l = LPARAM(((r.1 + r.3 / 2.0) as isize) << 16 | (r.0 + r.2 / 2.0) as isize);
                let mut suite = vec![(WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)];
                if double {
                    suite.extend([(WM_LBUTTONDBLCLK, 1), (WM_LBUTTONUP, 0)]);
                }
                for (m, w) in suite {
                    let _ = PostMessageW(h, m, WPARAM(w), l);
                }
                pomper(60);
            };
            let titre = || with(|p| p.pile.as_ref().unwrap().titre()).unwrap();
            basculer_dossier(&e.0, "essai-reel\\", "Essai", 600, 900);
            pomper(100);
            assert_eq!((titre().as_str(), with(|p| p.pile.as_ref().unwrap().elements.len())), ("Essai", Some(3)));
            // Un double-clic sur un dossier n'y entre qu'une fois, et n'ouvre pas ce qu'il contient.
            clic(Act::Element(0), true);
            assert_eq!(titre(), "Sous");
            assert!(ouvert());
            clic(Act::Retour, false);
            assert_eq!(titre(), "Essai");
            // Un fichier ajouté apparaît tout seul.
            std::fs::write(e.0.join("c.txt"), "").unwrap();
            pomper(2200);
            assert_eq!(with(|p| p.pile.as_ref().unwrap().elements.len()), Some(4));
            // Clic droit : le menu de Windows s'ouvre, le panneau reste là pendant et après.
            let temoin = std::thread::spawn(move || {
                assert!(SetThreadDesktop(bureau) != 0);
                let t = Instant::now();
                while t.elapsed().as_secs() < 10 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    if FindWindowW(crate::menu::CLASSE, PCWSTR::null()).is_ok_and(|m| IsWindowVisible(m).as_bool()) {
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        let p = FindWindowW(w!("FerrisdeskPanneau"), PCWSTR::null()).is_ok_and(|p| IsWindowVisible(p).as_bool());
                        let _ = PostMessageW(FindWindowW(w!("FerrisdeskMenu"), PCWSTR::null()).unwrap(), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                        return Some(p);
                    }
                }
                None
            });
            let (h, r) = with(|p| (p.hwnd, p.zones.iter().find(|z| z.1 == Act::Element(1)).unwrap().0)).unwrap();
            let _ = PostMessageW(h, WM_RBUTTONUP, WPARAM(0), LPARAM(((r.1 + 20.0) as isize) << 16 | (r.0 + 20.0) as isize));
            pomper(300);
            assert_eq!(temoin.join().unwrap(), Some(true));
            assert!(ouvert() && with(|p| p.occupe) == Some(false));
            // Clavier : flèche, Entrée (dans le dossier), Retour arrière, Échap.
            let h = with(|p| p.hwnd).unwrap();
            let touche = |k: VIRTUAL_KEY| {
                let _ = PostMessageW(h, WM_KEYDOWN, WPARAM(k.0 as usize), LPARAM(0));
                pomper(40);
            };
            touche(VK_DOWN);
            touche(VK_RETURN);
            assert_eq!(titre(), "Sous");
            touche(VK_BACK);
            assert_eq!(titre(), "Essai");
            touche(VK_ESCAPE);
            assert!(!ouvert());
            // Un second clic sur l'icône referme.
            basculer_dossier(&e.0, "essai-reel\\", "Essai", 600, 900);
            assert!(ouvert());
            basculer_dossier(&e.0, "essai-reel\\", "Essai", 630, 890);
            assert!(!ouvert());
        })
        .join()
        .unwrap();
    }
}
