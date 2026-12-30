//! Le dock : une rangée d'icônes au bord de l'écran (en bas, en haut ou sur un côté), qui peut
//! remplacer la barre des tâches de Windows.
//!
//! - Démarrer, les applis gardées, les dossiers gardés, les Téléchargements et la Corbeille,
//!   puis les applis seulement ouvertes (un point dessous) ;
//! - un clic sur un dossier montre son contenu à côté (pile.rs) ; un fichier lâché sur
//!   un dossier y est rangé ;
//! - les fenêtres réduites, au bout ;
//! - la zone de notification (réseau, volume, heure, icônes
//!   cachées) et un coin « afficher le bureau » quand le dock remplace la barre ;
//! - les icônes grossissent sous la souris (effet loupe) ;
//! - clic : ouvrir, ramener devant, réduire ; plusieurs fenêtres : liste au choix ;
//! - clic droit : garder / retirer du dock, nouvelle fenêtre, fermer.
//!
//! Un dock par écran : chacun peut avoir ses propres applis gardées et ne montrer
//! que les fenêtres ouvertes sur son écran. Au survol, un aperçu des fenêtres
//! (apercu.rs) ; les boutons de droite ouvrent un panneau (panneau.rs).
//!
//! En mode « remplacer la barre des tâches », la barre de Windows est cachée
//! (et remise telle quelle quand on décoche l'option ou qu'on quitte Ferrisdesk), et
//! le dock réserve sa place au bord de l'écran : les fenêtres agrandies s'arrêtent
//! là, comme avec la vraie barre.
//!
//! Les quatre côtés partagent le même dessin. Tout se mesure le long du dock (`a`, `la`) et
//! depuis le bord de l'écran (`d`, `ld`) ; `cadre` en fait un rectangle.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, Effet, DockCote};
use crate::i18n::tr;
use crate::render::{Canvas, Image, Text};
use crate::panneau::{self, Genre};
use crate::pile;
use crate::pastilles::{self, Pastille};
use crate::enclos::{show_menu_en, Entry};

/// Les claviers installés, au choix.
fn choisir_langue() {
    let Some(hwnd) = with(|d| d.hwnd) else { return };
    // Avant le menu, qui passe devant.
    let cible = crate::clavier::cible();
    let actuel = crate::clavier::actuel();
    let l: Vec<_> = crate::clavier::liste().into_iter().map(crate::clavier::decrire).collect();
    let mut m: Vec<Entry> = l.iter().enumerate().map(|(i, c)| Entry::Item(100 + i as u32, &c.nom, c.hkl == actuel)).collect();
    m.push(Entry::Sep);
    m.push(Entry::Item(1, tr("Réglages de langue de Windows…", "Windows language settings…"), false));
    m.push(Entry::Item(9, tr("Réglages du dock…", "Dock settings…"), false));
    match show_menu_bas(hwnd, &m) {
        1 => extras::open_uri(w!("ms-settings:regionlanguage")),
        9 => reglages::open_tab(reglages::onglet::DOCK),
        n if n >= 100 => {
            if let (Some(c), Some(h)) = (l.get(n as usize - 100), cible) {
                crate::clavier::changer(h, c.hkl);
            }
        }
        _ => {}
    }
}

/// Menu du dock : s'ouvre à côté de l'icône (même agrandie par la loupe), et la loupe
/// reste en place tant que le menu est ouvert.
fn show_menu_bas(hwnd: HWND, entries: &[Entry]) -> u32 {
    let place = debut_menu();
    let cmd = show_menu_en(hwnd, entries, place);
    fin_menu(hwnd);
    cmd
}

/// Marque le menu comme ouvert ; renvoie le point où l'ouvrir : sous la souris, mais à côté de
/// l'icône.
fn debut_menu() -> (POINT, TRACK_POPUP_MENU_FLAGS) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let cote = config::get().dock_cote;
    let bord = with(|d| {
        d.menu = true;
        // L'aperçu des fenêtres (ouvert, ou sur le point de s'ouvrir) cacherait le menu.
        d.vise = None;
        unsafe {
            let _ = KillTimer(d.hwnd, APERCU);
        }
        let m = d.mouse?;
        let r = *d.rects.iter().find(|r| d.sur(**r, m, 4.0))?;
        let (x, y) = d.point(m, d.profondeur(r).max(d.bar_height()) + 6.0 * d.s);
        Some((d.win.0 + x as i32, d.win.1 + y as i32))
    })
    .flatten();
    apercu::fermer();
    match (bord, cote.vertical()) {
        (Some((x, _)), true) => pt.x = x,
        (Some((_, y)), false) => pt.y = y,
        _ => {}
    }
    let alignement = match cote {
        DockCote::Bas => TPM_BOTTOMALIGN,
        DockCote::Haut | DockCote::Gauche => TPM_TOPALIGN,
        DockCote::Droite => TPM_RIGHTALIGN,
    };
    (pt, alignement)
}

/// Le menu est refermé : la loupe suit de nouveau la souris, ou s'éteint si elle est partie.
fn fin_menu(hwnd: HWND) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    with(|d| {
        d.menu = false;
        let dedans = p.x >= d.win.0 && p.x < d.win.0 + d.win.2 && p.y >= d.win.1 && p.y < d.win.1 + d.win.3;
        let place = d.place((p.x - d.win.0) as f32, (p.y - d.win.1) as f32).filter(|_| dedans);
        if place.is_some() {
            d.mouse = place;
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
        } else {
            d.mouse = None;
            d.left_at = Some(Instant::now());
        }
        d.start_anim();
    });
}
use crate::ouvrir_avec::{self, Moyen};
use crate::{apercu, appid, appmenu, corbeille, demarrer, ecrans, extras, media, perf, reglages, stash, trayhost, Surface};

const ANIM: usize = 1;
const REFRESH: usize = 2;
/// Attente avant de montrer l'aperçu des fenêtres.
const APERCU: usize = 3;
/// Animation des icônes de performances.
const PERF: usize = 4;
/// Des fichiers attendent au-dessus d'une appli ouverte.
const RESSORT: usize = 5;
const WM_MOUSELEAVE_: u32 = 0x02A3;
const WM_APPBAR: u32 = WM_APP + 60;
/// La liste des icônes de notification a changé.
const WM_TRAY_CHANGED: u32 = WM_APP + 61;

// Touches
const VK_WIN: u16 = 0x5B;

#[derive(Clone)]
enum Kind {
    Start,
    /// `wins` : fenêtres montrées par ce dock ; `ailleurs` : celles des autres écrans.
    App { key: String, path: PathBuf, pinned: bool, wins: Vec<HWND>, ailleurs: Vec<HWND> },
    /// Fenêtre réduite (section de droite, comme sur macOS).
    Minimized(HWND),
    Trash,
    /// Raccourci vers le dossier Téléchargements (à gauche de la Corbeille).
    Downloads,
    /// Dossier gardé. `commun` : il a l'icône jaune de tout le monde, on y écrit son initiale.
    Dossier { key: String, path: PathBuf, commun: bool },
    /// Performances du PC : rang dans `Dock::tuiles`, et longueur.
    Perf(usize, f32),
    /// Zone de notification (quand le dock remplace la barre des tâches).
    TrayChevron,
    TrayNet,
    TrayVol,
    /// Langue du clavier (« FRA »).
    TrayLangue(String),
    TrayClock,
    ShowDesktop,
}

impl Kind {
    /// Longueur relative, le long du dock (1 = une icône).
    fn longueur(&self, vertical: bool) -> f32 {
        match self {
            Kind::TrayClock if vertical => 0.72,
            Kind::TrayChevron | Kind::TrayNet | Kind::TrayVol => 0.55,
            Kind::TrayLangue(_) => 0.72,
            Kind::TrayClock => 1.45,
            Kind::Perf(_, l) => *l,
            Kind::ShowDesktop => 0.22,
            _ => 1.0,
        }
    }

    /// La rangée où cette icône peut être déplacée à la souris.
    fn rangee(&self) -> Option<u8> {
        match self {
            Kind::App { pinned: true, .. } => Some(0),
            Kind::Dossier { .. } => Some(1),
            Kind::App { .. } => Some(2),
            _ => None,
        }
    }

    /// Les icônes d'applis grossissent sous la souris ; pas la zone de notification.
    fn magnifies(&self) -> bool {
        matches!(self, Kind::Start | Kind::App { .. } | Kind::Minimized(_) | Kind::Trash | Kind::Downloads | Kind::Dossier { .. })
    }
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    name: String,
    icon: Option<Arc<Image>>,
    badge: Option<Pastille>,
}

impl Item {
    fn new(kind: Kind, name: impl Into<String>, icon: Option<Arc<Image>>) -> Self {
        Self { kind, name: name.into(), icon, badge: None }
    }
}

/// Une icône qu'on est en train de déplacer à la souris.
#[derive(Clone)]
struct Glisse {
    /// Position actuelle de l'icône dans `items` (elle change quand elle passe devant une autre).
    idx: usize,
    /// Position de la souris le long du dock.
    x: f32,
    /// Écart entre la souris et le début de l'icône au moment de la saisir.
    dx: f32,
}

/// Des fichiers sont glissés au-dessus du dock.
#[derive(Clone, Copy, PartialEq)]
enum Depot {
    Non,
    /// Lâchés là, ils seront gardés dans le dock.
    Garder,
    /// Au milieu d'un dossier : ils y seront rangés.
    Dossier(usize),
    /// Au milieu d'une appli : elle les ouvrira.
    Ouvrir(usize),
}

struct Dock {
    /// Le bord de l'écran où il est (relu dans les réglages par `relayout`).
    cote: DockCote,
    /// Un menu du dock est ouvert (la loupe ne doit pas s'éteindre).
    menu: bool,
    /// Une fenêtre est maximisée sur cet écran.
    maximisee: bool,
    tuiles: Vec<perf::Tuile>,
    /// Ce qu'il y a derrière chaque tuile (x, y, largeur, rang, pixels), pour les animer sans
    /// redessiner tout le dock.
    fonds: Vec<(i32, i32, i32, usize, Vec<u32>)>,
    /// Son fond, là où va le verre flou (voir verre.rs).
    forme: Option<crate::verre::Forme>,
    perf_timer: bool,
    /// Les cercles et les chiffres dessinés en dernier par `animer_perf`.
    perf_montre: ([u16; 7], String),
    hwnd: HWND,
    /// Y a-t-il un dock sur plusieurs écrans ?
    plusieurs: bool,
    /// L'écran de ce dock (voir ecrans.rs).
    ecran: String,
    hmon: HMONITOR,
    s: f32,
    mon: RECT,
    work: RECT,
    win: (i32, i32, i32, i32),
    canvas: Canvas,
    surface: Surface,
    text: Text,
    regular: Text,
    icons_font: Text,
    items: Vec<Item>,
    icon_cache: HashMap<String, Option<Arc<Image>>>,
    mouse: Option<f32>,
    hover_t: f32,
    hide_t: f32,
    hidden_fs: bool,
    /// L'icône du dossier Téléchargements, et la couleur de Windows qu'elle a prise.
    telechargements: Option<([u8; 3], Option<Arc<Image>>)>,
    rects: Vec<(f32, f32, f32, f32)>,
    left_at: Option<Instant>,
    timer_on: bool,
    appbar: bool,
    /// Place réservée au bord de l'écran (pour ne pas la redemander sans raison).
    reserve: RECT,
    clock: String,
    /// Élément sous la souris, pour l'aperçu.
    vise: Option<usize>,
    /// Ordre des applis ouvertes non gardées : celui d'ouverture, comme la barre des
    /// tâches de Windows. Il ne change plus quand on clique sur une appli.
    ordre: Vec<String>,
    /// Bouton enfoncé sur une appli (indice, place le long du dock) : devient un glissement après quelques pixels.
    appui: Option<(usize, f32)>,
    glisse: Option<Glisse>,
    depot: Depot,
    /// Appli sous les fichiers glissés : sa clé, et comment elle les ouvrirait.
    essai: Option<(String, Option<Moyen>)>,
    /// La même, si elle est ouverte : attendre dessus montre ses fenêtres, l'une après l'autre.
    ressort: Option<(String, Vec<HWND>, usize)>,
    /// Applis gardées déjà lues : réglages d'alors, quand, chemins et identités.
    gardees: Option<(Arc<config::Config>, Instant, Vec<(String, String)>)>,
    clavier: Option<crate::clavier::Clavier>,
    /// Dernière image des tuiles de performances.
    anime: Option<Instant>,
    /// Ce qui est à l'écran : réglages d'alors, et empreinte de tout ce qui se voit.
    montre: Option<(Arc<config::Config>, u64)>,
    /// Dossiers gardés : nom, icône, et si c'est l'icône commune.
    dossiers: HashMap<String, (String, Option<Arc<Image>>, bool)>,
}

thread_local! {
    static D: RefCell<Vec<Dock>> = const { RefCell::new(Vec::new()) };
    /// Le dock dont on traite un message en ce moment.
    static COURANT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    /// Fenêtres déjà invitées à poser leur petite icône d'état.
    static INVITEES: RefCell<std::collections::HashSet<isize>> = RefCell::new(std::collections::HashSet::new());
}

/// Désigne le dock visé par `with`, le temps de vivre de cette valeur.
struct Pour(isize);

fn pour(h: HWND) -> Pour {
    Pour(COURANT.with(|c| c.replace(h.0 as isize)))
}

impl Drop for Pour {
    fn drop(&mut self) {
        COURANT.with(|c| c.set(self.0));
    }
}

fn with<R>(f: impl FnOnce(&mut Dock) -> R) -> Option<R> {
    let h = COURANT.with(|c| c.get());
    D.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.iter_mut().find(|d| d.hwnd.0 as isize == h).map(f)))
}

fn docks() -> Vec<HWND> {
    D.with(|s| s.try_borrow().map(|g| g.iter().map(|d| d.hwnd).collect()).unwrap_or_default())
}

/// Applique `f` à chaque dock.
fn chacun(mut f: impl FnMut(&mut Dock)) {
    for h in docks() {
        let _p = pour(h);
        with(&mut f);
    }
}

/// Repasse devant les autres fenêtres « toujours visibles ».
pub(crate) fn remonter() {
    for h in docks() {
        unsafe {
            let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

pub(crate) fn recomposer() {
    chacun(|d| {
        d.refresh();
        d.start_anim();
    });
}

// ---------------------------------------------------------------------------
// Applis gardées (communes à tous les écrans, ou propres à chacun)

fn epingles(ecran: &str) -> Vec<String> {
    let c = config::get();
    match c.dock_apps_ecran.get(ecran) {
        Some(v) if c.dock_par_ecran => v.clone(),
        _ => c.dock_apps.clone(),
    }
}

/// Change les applis gardées du dock de cet écran. La première fois, un écran
/// part d'une copie de la liste commune.
fn changer_epingles(ecran: &str, f: impl FnOnce(&mut Vec<String>)) {
    config::update(|c| {
        if c.dock_par_ecran {
            let commun = c.dock_apps.clone();
            f(c.dock_apps_ecran.entry(ecran.to_string()).or_insert(commun));
        } else {
            f(&mut c.dock_apps);
        }
    });
}

/// Un dossier gardé finit par « \ » dans les réglages : on le reconnaît sans toucher au
/// disque, qui peut être un serveur qui ne répond pas.
fn est_dossier(p: &str) -> bool {
    p.ends_with('\\')
}

/// Le chemin d'un dossier gardé, sans la barre de la fin (sauf « D:\ »).
fn chemin_dossier(p: &str) -> PathBuf {
    PathBuf::from(if p.len() > 3 { p.trim_end_matches('\\') } else { p })
}

/// Ce chemin, comme on l'écrit dans les réglages.
fn epingle(p: &Path) -> String {
    let t = p.display().to_string();
    if !est_dossier(&t) && p.is_dir() { format!("{t}\\") } else { t }
}

/// Garde ces applis, fichiers ou dossiers dans le dock de cet écran.
fn garder(ecran: &str, chemins: &[PathBuf]) {
    let neufs: Vec<String> = chemins.iter().map(|p| epingle(p)).collect();
    changer_epingles(ecran, |v| {
        for p in neufs {
            if !v.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                v.push(p);
            }
        }
    });
}

/// Garde dans le dock de cet écran une appli choisie dans la vue des applis : son programme
/// si elle en a un, sinon son identifiant (applis du Store).
pub(crate) fn garder_appli(ecran: &str, id: &str, programme: Option<String>) {
    let p = programme.unwrap_or_else(|| epingle_store(id));
    let deja = identite(&p);
    changer_epingles(ecran, |v| {
        if !v.iter().any(|x| identite(x) == deja) {
            v.push(p);
        }
    });
    recomposer();
}

/// Jusqu'à la 0.2.8, un dossier déposé sur le dock était gardé comme une appli.
fn reconnaitre_dossiers() {
    let c = config::get();
    let ancien = |p: &String| !est_dossier(p) && !["lnk", "exe", "url"].iter().any(|e| Path::new(p).extension().is_some_and(|x| x.eq_ignore_ascii_case(e))) && Path::new(p).is_dir();
    let trouves: Vec<String> = c.dock_apps.iter().chain(c.dock_apps_ecran.values().flatten()).filter(|p| ancien(p)).cloned().collect();
    if !trouves.is_empty() {
        config::update(|c| {
            for p in c.dock_apps.iter_mut().chain(c.dock_apps_ecran.values_mut().flatten()).filter(|p| trouves.contains(p)) {
                p.push('\\');
            }
        });
    }
}

/// Choisir un dossier à garder dans le dock de cet écran.
fn choisir_dossier(hwnd: HWND, ecran: &str) {
    if let Some(p) = stash::pick_folder(hwnd, tr("Dossier à garder dans le dock", "Folder to keep in the dock")) {
        garder(ecran, &[p]);
        recomposer();
    }
}

/// Depuis les réglages : le dock de l'écran où est leur fenêtre.
pub fn ajouter_dossier(hwnd: HWND) {
    let ici = ecrans::de_fenetre(hwnd);
    let ecran = ecrans::tous().into_iter().find(|e| e.hmon == ici).map(|e| e.cle).unwrap_or_default();
    choisir_dossier(hwnd, &ecran);
}

/// L'heure et la zone de notification : dans le dock, sauf si l'îlot s'en charge.
fn heure_ici() -> bool {
    let c = config::get();
    c.dock_heure || !c.ilot
}

/// La zone de notification est dans le dock : dès que l'option est cochée (même
/// si la barre de Windows reste affichée), ou quand le dock remplace la barre et
/// qu'il n'y a pas d'îlot pour l'accueillir.
fn zone_ici() -> bool {
    let c = config::get();
    c.dock && (c.dock_zone || (c.dock_barre && !c.ilot))
}

/// L'hôte des icônes de notification doit tourner : la zone est affichée par
/// le dock, ou par l'îlot quand le dock remplace la barre.
fn hote_icones() -> bool {
    replacing() || zone_ici()
}

// ---------------------------------------------------------------------------
// Barre des tâches de Windows

fn taskbars() -> Vec<HWND> {
    let mut out = Vec::new();
    for classe in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut h = HWND::default();
        while let Ok(n) = unsafe { FindWindowExW(HWND::default(), h, classe, PCWSTR::null()) } {
            if n.is_invalid() || out.len() > 32 {
                break;
            }
            h = n;
            // (Pas notre propre « Shell_TrayWnd », celle de l'hôte des icônes.)
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            if pid != std::process::id() {
                out.push(h);
            }
        }
    }
    out
}

/// Cache (ou remet) la barre des tâches de Windows. Son état d'origine
/// (masquage automatique ou non) est retenu pour être remis à l'identique.
pub fn set_taskbar_hidden(hide: bool) {
    let bars = taskbars();
    let Some(main) = bars.first().copied() else { return };
    unsafe {
        let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: main, ..Default::default() };
        if hide {
            let cfg = config::get();
            if cfg.barre_etat_origine == 0 {
                let st = trayhost::appbar(ABM_GETSTATE, &mut abd) as u32;
                config::update(|c| c.barre_etat_origine = st | 0x100);
            }
            // Masquage automatique : Windows ne réserve plus sa place.
            abd.lParam = LPARAM(ABS_AUTOHIDE as isize);
            trayhost::appbar(ABM_SETSTATE, &mut abd);
            for b in &bars {
                let _ = ShowWindow(*b, SW_HIDE);
            }
        } else {
            let orig = config::get().barre_etat_origine;
            let st = if orig & 0x100 != 0 { orig & 0xFF } else { ABS_ALWAYSONTOP };
            abd.lParam = LPARAM(st as isize);
            trayhost::appbar(ABM_SETSTATE, &mut abd);
            for b in &bars {
                let _ = ShowWindow(*b, SW_SHOWNA);
            }
            config::update(|c| c.barre_etat_origine = 0);
        }
    }
}

fn replacing() -> bool {
    let c = config::get();
    c.dock && c.dock_barre
}

// ---------------------------------------------------------------------------
// Démarrage

pub fn config_changed() {
    static DOSSIERS: std::sync::Once = std::sync::Once::new();
    DOSSIERS.call_once(reconnaitre_dossiers);
    let cfg = config::get();
    if D.with(|s| s.borrow().iter().any(|d| d.cote != cfg.dock_cote)) {
        // Ouverts pour l'ancienne place du dock.
        panneau::fermer();
        apercu::fermer();
    }
    let voulus = if cfg.dock { ecrans::choisis(cfg.dock_tous_ecrans) } else { Vec::new() };
    let presents: Vec<(HWND, String)> = D.with(|s| s.borrow().iter().map(|d| (d.hwnd, d.ecran.clone())).collect());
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
    chacun(|d| {
        d.update_appbar();
        d.relayout();
        d.refresh();
        d.start_anim();
    });
    if !cfg.dock_apercus || !cfg.dock {
        apercu::fermer();
    }
    if cfg.dock_pastilles && cfg.dock {
        pastilles::suivre_corbeille();
    }
    // La barre de Windows : cachée seulement si le dock la remplace.
    let hidden_now = taskbars().first().is_some_and(|b| unsafe { !IsWindowVisible(*b).as_bool() });
    if replacing() {
        set_taskbar_hidden(true);
        watch_taskbar(true);
    } else {
        watch_taskbar(false);
        if hidden_now || config::get().barre_etat_origine != 0 {
            set_taskbar_hidden(false);
        }
    }
    if !cfg.dock_menu_suit || !replacing() || cfg.lanceur {
        demarrer::rendre();
    }
    // Les icônes de notification : reçues par Ferrisdesk dès que la zone est affichée
    // quelque part (dock ou îlot), barre de Windows cachée ou non.
    match docks().first().copied() {
        Some(h) if hote_icones() => {
            trayhost::start(h, WM_TRAY_CHANGED);
            trayhost::prevenir(h);
        }
        _ => {
            trayhost::stop();
            INVITEES.with(|v| v.borrow_mut().clear());
            panneau::fermer();
        }
    }
}

thread_local! {
    static SHOW_HOOK: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

/// Surveille la barre de Windows : si elle se remontre (touche Windows, menu
/// Démarrer...), elle est recachée aussitôt, sans attendre.
fn watch_taskbar(on: bool) {
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    unsafe extern "system" fn on_show(_: HWINEVENTHOOK, _event: u32, h: HWND, id_object: i32, _: i32, _: u32, _: u32) {
        if id_object != 0 || !replacing() {
            return;
        }
        let mut cls = [0u16; 40];
        let n = GetClassNameW(h, &mut cls);
        let c = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if (c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd") && GetWindowThreadProcessId(h, None) != windows::Win32::System::Threading::GetCurrentThreadId() {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    let cur = SHOW_HOOK.with(|c| c.get());
    unsafe {
        if on && cur == 0 {
            const EVENT_OBJECT_SHOW: u32 = 0x8002;
            let h = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_show), 0, 0, 0x0000 | 0x0002 /* OUTOFCONTEXT | SKIPOWNPROCESS */);
            SHOW_HOOK.with(|c| c.set(h.0 as isize));
        } else if !on && cur != 0 {
            let _ = UnhookWinEvent(HWINEVENTHOOK(cur as *mut c_void));
            SHOW_HOOK.with(|c| c.set(0));
        }
    }
}

/// Explorer a redémarré : la barre des tâches est revenue, on la recache.
pub fn explorer_restarted() {
    // La nouvelle barre de l'Explorateur passe devant l'hôte des icônes : on
    // reprend la première place, sinon les applis n'écrivent plus qu'à elle.
    trayhost::keep_on_top();
    if replacing() {
        set_taskbar_hidden(true);
        chacun(|d| {
            d.appbar = false;
            d.reserve = RECT::default();
            d.update_appbar();
        });
    }
}

pub fn shutdown() {
    trayhost::stop();
    panneau::fermer();
    apercu::fermer();
    watch_taskbar(false);
    for h in docks() {
        destroy(h);
    }
    if config::get().barre_etat_origine != 0 {
        set_taskbar_hidden(false);
    }
    demarrer::rendre();
}

thread_local! {
    /// Ce que le dock de chaque écran occupe en ce moment : son bord, et son épaisseur (0 caché).
    static PLACES: RefCell<HashMap<String, (DockCote, i32)>> = RefCell::new(HashMap::new());
}

/// Le bord et l'épaisseur du dock de cet écran : l'îlot, en haut lui aussi, se pousse.
pub fn place_prise(ecran: &str) -> (DockCote, i32) {
    PLACES.with(|p| p.borrow().get(ecran).copied()).unwrap_or((DockCote::Bas, 0))
}

fn noter_place(ecran: &str, place: (DockCote, i32)) {
    if place_prise(ecran) != place {
        PLACES.with(|p| p.borrow_mut().insert(ecran.to_string(), place));
        crate::ilot::suivre_dock(ecran);
    }
}

fn destroy(h: HWND) {
    let retire = D.with(|s| {
        let mut s = s.borrow_mut();
        s.iter().position(|d| d.hwnd == h).map(|i| s.remove(i))
    });
    if let Some(d) = retire {
        noter_place(&d.ecran, (DockCote::Bas, 0));
        unsafe {
            let _ = DeregisterShellHookWindow(h);
            if d.appbar {
                let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: h, ..Default::default() };
                trayhost::appbar(ABM_REMOVE, &mut abd);
            }
            crate::glisser::refuser(h);
            crate::verre::retirer(h);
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
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskDock"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskDock"), w!("Ferrisdesk Dock"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        crate::glisser::accepter(hwnd, DROPEFFECT_LINK, Some(survol_depot));
        let d = Dock::nouveau(hwnd, ecran);
        D.with(|s| s.borrow_mut().push(d));
        let _p = pour(hwnd);
        with(|d| {
            d.update_appbar();
            d.relayout();
            d.refresh();
            d.draw();
        });
        // Windows prévient quand une fenêtre réclame l'attention.
        let _ = RegisterShellHookWindow(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, REFRESH, 1000, None);
    }
}

// ---------------------------------------------------------------------------
// Fenêtres ouvertes

pub(crate) fn exe_of(h: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(proc);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Les fenêtres « d'applis » visibles, comme dans la barre des tâches.
/// Une fenêtre maximisée (et pas réduite) sur cet écran ?
pub(crate) fn fenetre_maximisee(hmon: HMONITOR) -> bool {
    app_windows_recentes().into_iter().any(|h| unsafe { IsZoomed(h).as_bool() && !IsIconic(h).as_bool() } && ecrans::de_fenetre(h) == hmon)
}

/// Une fenêtre d'appli, sur n'importe quel bureau virtuel (elle peut y être cachée par Windows).
pub(crate) fn fenetre_appli(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return false;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        ex & WS_EX_TOOLWINDOW.0 == 0 || ex & WS_EX_APPWINDOW.0 != 0
    }
}

/// La même liste, relue au plus quatre fois par seconde : les docks et les îlots de chaque
/// écran la demandent tous en même temps.
pub(crate) fn app_windows_recentes() -> Vec<HWND> {
    thread_local!(static LUE: RefCell<Option<(Instant, Vec<HWND>)>> = const { RefCell::new(None) });
    LUE.with(|l| {
        let mut l = l.borrow_mut();
        match &*l {
            Some((t, v)) if t.elapsed().as_millis() < 250 => v.clone(),
            _ => {
                let v = app_windows();
                *l = Some((Instant::now(), v.clone()));
                v
            }
        }
    })
}

/// Le programme et l'identifiant d'une fenêtre. Ils ne changent presque jamais : relus à chaque
/// fois pendant ses dix premières secondes (certaines applis donnent leur identifiant en
/// retard), puis toutes les dix secondes.
fn programme_et_id(h: HWND) -> Option<(String, Option<String>)> {
    struct Lue {
        pid: u32,
        vue: Instant,
        lue: Instant,
        exe: String,
        id: Option<String>,
    }
    thread_local!(static LUES: RefCell<HashMap<isize, Lue>> = Default::default());
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let cle = h.0 as isize;
    let (deja, vue) = LUES.with(|l| match l.borrow().get(&cle).filter(|e| e.pid == pid) {
        Some(e) if e.vue.elapsed().as_secs() >= 10 && e.lue.elapsed().as_secs() < 10 => (Some((e.exe.clone(), e.id.clone())), e.vue),
        Some(e) => (None, e.vue),
        None => (None, Instant::now()),
    });
    if deja.is_some() {
        return deja;
    }
    let exe = exe_of(h)?;
    let id = appmenu::app_id(h);
    LUES.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|h, _| unsafe { IsWindow(HWND(*h as *mut c_void)).as_bool() });
        l.insert(cle, Lue { pid, vue, lue: Instant::now(), exe: exe.clone(), id: id.clone() });
    });
    Some((exe, id))
}

pub(crate) fn app_windows() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<HWND>);
        if !fenetre_appli(h) {
            return TRUE;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
        if cloaked != 0 {
            return TRUE;
        }
        out.push(h);
        TRUE
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

fn lnk_target(p: &std::path::Path) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 512];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
    }
}

const STORE: &str = "shell:AppsFolder\\";

/// Une appli du Store n'a pas de fichier à lancer : le dock la garde par son identifiant.
pub(crate) fn epingle_store(id: &str) -> String {
    format!("{STORE}{id}")
}

pub(crate) fn appli_store(p: &str) -> Option<&str> {
    p.get(..STORE.len()).filter(|d| d.eq_ignore_ascii_case(STORE)).map(|_| &p[STORE.len()..])
}

/// L'appli que désigne une épingle (raccourci, programme ou appli du Store).
pub(crate) fn identite(p: &str) -> String {
    match appli_store(p) {
        Some(id) => format!("uwp:{id}"),
        None if p.to_lowercase().ends_with(".lnk") => identite_raccourci(p),
        None => appid::identity(p),
    }
}

/// Une appli du Store gardée par son identifiant (`uwp:Famille!Appli`), mais dont le programme
/// ouvre lui-même ses fenêtres (`pkg:famille\\…`), comme Outlook ou le Terminal.
fn meme_paquet(epingle: &str, ouverte: &str) -> bool {
    let famille = epingle.strip_prefix("uwp:").and_then(|i| i.split_once('!')).map(|i| i.0);
    let paquet = ouverte.strip_prefix("pkg:").and_then(|p| p.split('\\').next());
    famille.zip(paquet).is_some_and(|(f, p)| f.eq_ignore_ascii_case(p))
}

/// Le nom d'une appli gardée. (Demandé chaque seconde : Windows n'est interrogé qu'une fois.)
fn nom_epingle(p: &str) -> String {
    thread_local!(static NOMS: RefCell<HashMap<String, String>> = Default::default());
    let Some(id) = appli_store(p) else { return appid::display_name(Path::new(p)) };
    NOMS.with(|n| n.borrow_mut().entry(id.to_string()).or_insert_with(|| stash::nom_appli(id).unwrap_or_else(|| id.to_string())).clone())
}

/// L'identité du programme visé par un raccourci. Le dock la demande chaque seconde pour chaque
/// appli gardée : le raccourci n'est relu que si le fichier a changé.
fn identite_raccourci(p: &str) -> String {
    type Lus = std::collections::HashMap<String, (std::time::SystemTime, String)>;
    thread_local!(static LUS: std::cell::RefCell<Lus> = Default::default());
    let chemin = std::path::Path::new(p);
    let date = std::fs::metadata(chemin).and_then(|m| m.modified()).ok();
    if let Some(id) = LUS.with(|l| l.borrow().get(p).filter(|v| Some(v.0) == date).map(|v| v.1.clone())) {
        return id;
    }
    // Raccourci d'une appli web : son identité est celle de l'appli, pas celle du navigateur.
    let id = lnk_app_id(chemin).map(|i| format!("pwa:{i}")).unwrap_or_else(|| appid::identity(&lnk_target(chemin).unwrap_or_default()));
    if let Some(d) = date.filter(|_| !id.is_empty()) {
        LUS.with(|l| l.borrow_mut().insert(p.to_string(), (d, id.clone())));
    }
    id
}

/// L'identifiant (AppUserModelID) d'un raccourci d'appli web de Chrome/Edge, s'il en est un.
/// C'est celui que portent ses fenêtres ; le `--app-id=` de la ligne de commande ne convient
/// pas, car Chrome en retire des lettres pour fabriquer l'identifiant.
fn lnk_app_id(p: &std::path::Path) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        appmenu::id_de(&link.cast().ok()?).filter(|i| i.contains("_crx_"))
    }
}

/// Le raccourci (menu Démarrer, bureau) qui lance cette appli web : c'est lui qu'on garde dans le dock.
fn raccourci_appli_web(id: &str) -> Option<PathBuf> {
    let mut racines: Vec<PathBuf> = Vec::new();
    for var in ["APPDATA", "PROGRAMDATA"] {
        if let Ok(v) = std::env::var(var) {
            racines.push(PathBuf::from(v).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
    }
    racines.push(stash::desktop_dir());
    fn chercher(dir: &std::path::Path, id: &str, niveau: u32) -> Option<PathBuf> {
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                if niveau < 3 {
                    if let Some(r) = chercher(&p, id, niveau + 1) {
                        return Some(r);
                    }
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) && lnk_app_id(&p).as_deref() == Some(id) {
                return Some(p);
            }
        }
        None
    }
    racines.iter().find_map(|r| chercher(r, id, 0))
}

pub(crate) fn window_icon(h: HWND) -> Option<Image> {
    unsafe {
        let mut r = 0usize;
        let _ = SendMessageTimeoutW(h, WM_GETICON, WPARAM(ICON_BIG as usize), LPARAM(0), SMTO_ABORTIFHUNG, 100, Some(&mut r));
        let hi = if r != 0 { r } else { GetClassLongPtrW(h, GCLP_HICON) };
        (hi != 0).then(|| stash::icon_to_image(HICON(hi as *mut c_void))).flatten()
    }
}

pub(crate) fn win_title(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn clock_text() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}|{:02}/{:02}/{}", t.wHour, t.wMinute, t.wDay, t.wMonth, t.wYear)
}

impl Dock {
    fn nouveau(hwnd: HWND, ecran: &str) -> Self {
        Self {
            hwnd,
            cote: config::get().dock_cote,
            plusieurs: false,
            ecran: ecran.to_string(),
            hmon: HMONITOR::default(),
            s: 1.0,
            mon: RECT::default(),
            work: RECT::default(),
            win: (0, 0, 1, 1),
            canvas: Canvas::new(1, 1),
            surface: unsafe { Surface::new(1, 1) },
            text: Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]),
            regular: Text::new(),
            icons_font: Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]),
            items: Vec::new(),
            icon_cache: HashMap::new(),
            mouse: None,
            hover_t: 0.0,
            hide_t: 0.0,
            hidden_fs: false,
            telechargements: None,
            rects: Vec::new(),
            left_at: None,
            timer_on: false,
            appbar: false,
            reserve: RECT::default(),
            clock: String::new(),
            vise: None,
            ordre: Vec::new(),
            appui: None,
            glisse: None,
            depot: Depot::Non,
            essai: None,
            ressort: None,
            gardees: None,
            montre: None,
            anime: None,
            clavier: None,
            dossiers: HashMap::new(),
            menu: false,
            maximisee: false,
            tuiles: Vec::new(),
            fonds: Vec::new(),
            forme: None,
            perf_timer: false,
            perf_montre: Default::default(),
        }
    }

    fn icon_for(&mut self, key: &str, path: &std::path::Path, win: Option<HWND>) -> Option<Arc<Image>> {
        if let Some(i) = self.icon_cache.get(key) {
            return i.clone();
        }
        let img = if let Some(id) = appli_store(&path.to_string_lossy()) {
            stash::icone_appli(id)
        } else if let Some(id) = key.strip_prefix("uwp:") {
            stash::icone_appli(id).or_else(|| win.and_then(window_icon))
        } else if key.starts_with("pwa:") { win.and_then(window_icon) } else { stash::load_item(path.to_path_buf()).icon };
        let img = img.map(Arc::new);
        self.icon_cache.insert(key.to_string(), img.clone());
        img
    }

    fn refresh(&mut self) {
        if self.glisse.is_some() {
            return; // pas de reconstruction pendant qu'on déplace une icône
        }
        let cfg = config::get();
        let maximisee = cfg.dock_auto && cfg.dock_auto_max && fenetre_maximisee(self.hmon);
        if maximisee != self.maximisee {
            self.maximisee = maximisee;
            if !self.hwnd.is_invalid() {
                self.start_anim(); // le dock se masque ou revient
            }
        }
        let mut running: Vec<(String, PathBuf, String, HWND)> = Vec::new();
        for h in app_windows_recentes() {
            let Some((exe, app_id)) = programme_et_id(h) else { continue };
            let lower = exe.to_lowercase();
            if lower.ends_with("\\applicationframehost.exe") {
                let t = win_title(h);
                // L'identifiant de l'appli, stable ; son titre peut changer (page, document).
                let id = app_id.unwrap_or_else(|| t.clone());
                running.push((format!("uwp:{id}"), PathBuf::from(&exe), t, h));
            } else if let Some(id) = app_id.filter(|i| i.contains("_crx_")) {
                // Appli web du navigateur (Chrome, Edge…) : sa propre icône et sa propre place,
                // pas celles du navigateur.
                let t = win_title(h);
                running.push((format!("pwa:{id}"), PathBuf::from(&exe), t, h));
            } else {
                let name = PathBuf::from(&exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                running.push((appid::identity(&exe), PathBuf::from(&exe), name, h));
            }
        }
        if replacing() {
            // Nouvelle fenêtre : son appli peut (re)poser sa petite icône d'état.
            INVITEES.with(|v| {
                let mut v = v.borrow_mut();
                for r in &running {
                    if v.insert(r.3 .0 as isize) {
                        trayhost::bouton_cree(r.3);
                    }
                }
            });
        }
        // Chaque dock ne montre que les fenêtres de son écran (s'il y en a plusieurs).
        let trier = cfg.dock_fenetres_ecran && self.plusieurs;
        let hmon = self.hmon;
        let ici = |h: &HWND| !trier || ecrans::de_fenetre(*h) == hmon;
        let mut items = vec![Item::new(Kind::Start, tr("Démarrer", "Start"), None)];
        let mut used = vec![false; running.len()];
        // Applis gardées : (chemin, identité du programme visé). Leurs fichiers ne sont relus que
        // toutes les cinq secondes, ou quand les réglages changent.
        let deja = self.gardees.take().filter(|g| Arc::ptr_eq(&g.0, &cfg) && g.1.elapsed().as_secs() < 5);
        let relire = deja.is_none();
        let mut pins: Vec<(String, String)> = deja.as_ref().map(|g| g.2.clone()).unwrap_or_default();
        self.gardees = deja;
        let mut dossiers: Vec<Item> = Vec::new();
        for p in &epingles(&self.ecran) {
            if est_dossier(p) {
                let (key, path) = (p.to_lowercase(), chemin_dossier(p));
                let (nom, icone, commun) = self
                    .dossiers
                    .entry(key.clone())
                    .or_insert_with(|| {
                        let (i, commun) = stash::icone_dossier(&path);
                        (stash::nom_dossier(&path), i.map(Arc::new), commun)
                    })
                    .clone();
                dossiers.push(Item::new(Kind::Dossier { key, path, commun }, nom, icone));
                continue;
            }
            if !relire {
                continue;
            }
            let mut p = p.clone();
            // L'appli a changé de dossier en se mettant à jour : on corrige l'épingle.
            if appli_store(&p).is_none() && !std::path::Path::new(&p).exists() {
                if let Some(new) = appid::resolve(&p) {
                    let new = new.display().to_string();
                    config::update(|c| {
                        let listes = std::iter::once(&mut c.dock_apps).chain(c.dock_apps_ecran.values_mut());
                        for a in listes.flatten().filter(|a| **a == p) {
                            *a = new.clone();
                        }
                    });
                    p = new;
                }
            }
            let id = identite(&p);
            // Une même appli gardée deux fois (raccourci et .exe) n'a qu'une icône.
            if id.is_empty() || !pins.iter().any(|x| x.1 == id) {
                pins.push((p, id));
            }
        }
        if relire {
            self.gardees = Some((cfg.clone(), Instant::now(), pins.clone()));
        }
        // D'abord les correspondances exactes, puis les applis ouvertes par un lanceur.
        let mut pin_wins: Vec<Vec<HWND>> = vec![Vec::new(); pins.len()];
        for (i, r) in running.iter().enumerate() {
            let hit = pins.iter().position(|p| p.1.eq_ignore_ascii_case(&r.0) || meme_paquet(&p.1, &r.0)).or_else(|| pins.iter().position(|p| appid::launched_by(&r.0, &p.1)));
            if let Some(n) = hit {
                pin_wins[n].push(r.3);
                used[i] = true;
            }
        }
        for ((p, _), wins) in pins.into_iter().zip(pin_wins) {
            let path = PathBuf::from(&p);
            let key = p.to_lowercase();
            let icon = self.icon_for(&key, &path, None);
            let (wins, ailleurs) = wins.into_iter().partition(&ici);
            let name = nom_epingle(&p);
            items.push(Item::new(Kind::App { key, path, pinned: true, wins, ailleurs }, name, icon));
        }
        let mut groups: Vec<(String, PathBuf, String, Vec<HWND>)> = Vec::new();
        for (i, r) in running.iter().enumerate() {
            if used[i] || !ici(&r.3) {
                continue;
            }
            if let Some(g) = groups.iter_mut().find(|g| g.0 == r.0) {
                g.3.push(r.3);
            } else {
                groups.push((r.0.clone(), r.1.clone(), r.2.clone(), vec![r.3]));
            }
        }
        // Ordre d'ouverture, stable : cliquer sur une appli la met devant les autres fenêtres
        // mais ne doit pas déplacer son icône. Une appli refermée perd sa place.
        for g in &groups {
            if !self.ordre.contains(&g.0) {
                self.ordre.push(g.0.clone());
            }
        }
        self.ordre.retain(|k| groups.iter().any(|g| g.0 == *k));
        groups.sort_by_key(|g| self.ordre.iter().position(|k| *k == g.0).unwrap_or(usize::MAX));
        // Les dossiers et la Corbeille : des repères fixes entre les applis gardées et
        // celles qui ne sont qu'ouvertes.
        items.extend(dossiers);
        // La vraie icône de la Corbeille de Windows, vide ou pleine (elle change quand on la remplit).
        let pleine = pastilles::corbeille_pleine();
        let icone_corbeille = self.icon_cache.entry(if pleine { "corbeille:pleine" } else { "corbeille:vide" }.to_string()).or_insert_with(|| corbeille::icone(pleine).map(Arc::new)).clone();
        if let Some(dossier) = stash::telechargements_dir().filter(|_| cfg.dock_telechargements) {
            // À la couleur de Windows, comme le bouton Démarrer.
            let accent = reglages::accent();
            if self.telechargements.as_ref().map(|t| t.0) != Some(accent) {
                self.telechargements = Some((accent, stash::load_item(dossier).icon.map(|i| Arc::new(i.teinte(accent)))));
            }
            let icone = self.telechargements.as_ref().and_then(|t| t.1.clone());
            items.push(Item::new(Kind::Downloads, tr("Téléchargements", "Downloads"), icone));
        }
        items.push(Item::new(Kind::Trash, tr("Corbeille", "Recycle Bin"), icone_corbeille));
        for (key, path, name, wins) in groups {
            let icon = self.icon_for(&key, &path, wins.first().copied());
            items.push(Item::new(Kind::App { key, path, pinned: false, wins, ailleurs: Vec::new() }, name, icon));
        }
        let mut minimized = Vec::new();
        // Fenêtres réduites : déjà sur l'icône de leur appli ; une vignette de
        // plus, à droite, seulement si l'option est cochée.
        for r in running.iter().filter(|r| cfg.dock_reduites && ici(&r.3)) {
            if unsafe { IsIconic(r.3).as_bool() } {
                let icon = self.icon_for(&r.0, &r.1, Some(r.3));
                minimized.push(Item::new(Kind::Minimized(r.3), win_title(r.3), icon));
            }
        }
        items.extend(minimized);
        self.tuiles.clear();
        if cfg.dock_perf {
            crate::sysinfo::start_perf();
            let p = crate::sysinfo::perf();
            perf::avancer(&p);
            self.tuiles = perf::tuiles(&cfg.perf_mesures, &p);
            let v = self.cote.vertical();
            items.extend(self.tuiles.iter().enumerate().map(|(i, t)| Item::new(Kind::Perf(i, if v { t.hauteur() } else { t.largeur() }), t.bulle(), None)));
        }
        if cfg.dock_perf != self.perf_timer && !self.hwnd.is_invalid() {
            self.perf_timer = cfg.dock_perf;
            unsafe {
                if cfg.dock_perf {
                    SetTimer(self.hwnd, PERF, 50, None);
                } else {
                    let _ = KillTimer(self.hwnd, PERF);
                }
            }
        }
        if zone_ici() {
            items.push(Item::new(Kind::TrayChevron, tr("Icônes cachées", "Hidden icons"), None));
            items.push(Item::new(Kind::TrayNet, tr("Réseau", "Network"), None));
            let vol = media::volume().map(|(v, m)| if m { tr("Son coupé", "Muted").to_string() } else { format!("Volume {:.0} %", v * 100.0) }).unwrap_or_default();
            items.push(Item::new(Kind::TrayVol, vol, None));
            if cfg.dock_langue && crate::clavier::liste().len() > 1 {
                let k = crate::clavier::actuel();
                if self.clavier.as_ref().is_none_or(|c| c.hkl != k) {
                    self.clavier = Some(crate::clavier::decrire(k));
                }
                if let Some(c) = &self.clavier {
                    items.push(Item::new(Kind::TrayLangue(c.court.clone()), c.nom.clone(), None));
                }
            }
        }
        if replacing() {
            if heure_ici() {
                items.push(Item::new(Kind::TrayClock, tr("Agenda et notifications", "Calendar and notifications"), None));
            }
            items.push(Item::new(Kind::ShowDesktop, tr("Afficher le bureau", "Show desktop"), None));
        }
        if cfg.dock_pastilles {
            for it in &mut items {
                it.badge = match &it.kind {
                    Kind::App { wins, .. } => pastilles::appli(wins, win_title),
                    Kind::Trash => pastilles::corbeille(),
                    _ => None,
                };
            }
        }
        self.items = items;
        self.clock = clock_text();
    }

    fn bar_height(&self) -> f32 {
        let b = config::get().dock_taille as f32 * self.s;
        b + b * 0.32 + 8.0 * self.s
    }

    /// En mode « barre des tâches », le dock réserve sa place au bord de l'écran.
    fn update_appbar(&mut self) {
        let cfg = config::get();
        let want = replacing() && !cfg.dock_auto;
        let edge = match cfg.dock_cote {
            DockCote::Bas => ABE_BOTTOM,
            DockCote::Haut => ABE_TOP,
            DockCote::Gauche => ABE_LEFT,
            DockCote::Droite => ABE_RIGHT,
        };
        // La bande d'épaisseur `h` contre ce bord.
        let bande = |mut r: RECT, h: i32| {
            match cfg.dock_cote {
                DockCote::Bas => r.top = r.bottom - h,
                DockCote::Haut => r.bottom = r.top + h,
                DockCote::Gauche => r.right = r.left + h,
                DockCote::Droite => r.left = r.right - h,
            }
            r
        };
        let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: self.hwnd, uCallbackMessage: WM_APPBAR, uEdge: edge, ..Default::default() };
        if want {
            if !self.appbar {
                trayhost::appbar(ABM_NEW, &mut abd);
                self.appbar = true;
            }
            let Some(e) = ecrans::par_cle(&self.ecran) else { return };
            self.s = e.echelle;
            let h = self.bar_height() as i32;
            let voulu = bande(e.rect, h);
            if voulu == self.reserve {
                return;
            }
            self.reserve = voulu;
            abd.rc = voulu;
            let mut poser = || {
                trayhost::appbar(ABM_QUERYPOS, &mut abd);
                abd.rc = bande(abd.rc, h);
                trayhost::appbar(ABM_SETPOS, &mut abd);
            };
            if cfg.dock_cote == DockCote::Haut {
                crate::ilot::ceder_la_place(&self.ecran, poser);
            } else {
                poser();
            }
        } else if self.appbar {
            trayhost::appbar(ABM_REMOVE, &mut abd);
            self.appbar = false;
            self.reserve = RECT::default();
        }
    }

    fn relayout(&mut self) {
        let Some(e) = ecrans::par_cle(&self.ecran) else { return };
        self.s = e.echelle;
        self.hmon = e.hmon;
        self.mon = e.rect;
        self.work = e.travail;
        if config::get().dock_cote == DockCote::Haut {
            self.work.top = crate::ilot::haut_sans_barre(&e);
        }
        self.plusieurs = config::get().dock_tous_ecrans && ecrans::tous().len() > 1;
        self.cote = config::get().dock_cote;
        let b = config::get().dock_taille as f32 * self.s;
        // Remplaçant de la barre : collé au bord de l'écran (sa place est réservée).
        let (m, z) = (self.mon, if replacing() { self.mon } else { self.work });
        // La loupe, et l'étiquette du côté du bureau (plus longue que haute).
        let epaisseur = (b * 1.75 + if self.cote.vertical() { 330.0 } else { 46.0 } * self.s) as i32;
        self.win = match self.cote {
            DockCote::Bas => (m.left, z.bottom - epaisseur, m.right - m.left, epaisseur),
            DockCote::Haut => (m.left, z.top, m.right - m.left, epaisseur),
            DockCote::Gauche => (z.left, z.top, epaisseur, z.bottom - z.top),
            DockCote::Droite => (z.right - epaisseur, z.top, epaisseur, z.bottom - z.top),
        };
        let (w, h) = (self.win.2, self.win.3);
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
            self.fonds.clear();
        }
    }

    // --- Le long du dock, et depuis le bord de l'écran ---

    /// Longueur disponible.
    fn long(&self) -> f32 {
        if self.cote.vertical() { self.canvas.h as f32 } else { self.canvas.w as f32 }
    }

    /// Un point : `a` le long du dock, `d` depuis le bord de l'écran.
    fn point(&self, a: f32, d: f32) -> (f32, f32) {
        let r = cadre(self.cote, &self.canvas, a, 0.0, d, 0.0);
        (r.0, r.1)
    }

    /// Le début et la longueur d'un rectangle, le long du dock.
    fn etendue(&self, r: R4) -> (f32, f32) {
        if self.cote.vertical() { (r.1, r.3) } else { (r.0, r.2) }
    }

    /// Jusqu'où va un rectangle depuis le bord de l'écran.
    fn profondeur(&self, r: R4) -> f32 {
        match self.cote {
            DockCote::Bas => self.canvas.h as f32 - r.1,
            DockCote::Haut => r.1 + r.3,
            DockCote::Gauche => r.0 + r.2,
            DockCote::Droite => self.canvas.w as f32 - r.0,
        }
    }

    /// Cette place, le long du dock, est-elle sur ce rectangle (à `marge` près) ?
    fn sur(&self, r: R4, a: f32, marge: f32) -> bool {
        let (debut, l) = self.etendue(r);
        a >= debut - marge && a < debut + l + marge
    }

    /// La place de la souris le long du dock. `None` sur l'étiquette d'un dock vertical : elle
    /// déborde loin sur le bureau, et la souris qui la traverse a quitté le dock.
    fn place(&self, x: f32, y: f32) -> Option<f32> {
        if !self.cote.vertical() {
            return Some(x);
        }
        let d = self.profondeur((x, y, 0.0, 0.0));
        (d <= self.rects.iter().map(|r| self.profondeur(*r)).fold(self.bar_height(), f32::max) + 6.0 * self.s).then_some(y)
    }

    /// Une image de l'animation des performances : seules leurs tuiles sont redessinées.
    fn animer_perf(&mut self) {
        if self.timer_on || self.fonds.is_empty() || self.hidden_fs || self.hide_t > 0.02 || self.glisse.is_some() {
            return; // caché, ou déjà redessiné en entier
        }
        // Des cercles immobiles et les mêmes chiffres : rien à redessiner.
        perf::avancer(&crate::sysinfo::perf());
        let vu = (perf::etat(), self.tuiles.iter().map(|t| t.texte(" ")).collect::<Vec<_>>().join("|"));
        if vu == self.perf_montre {
            return;
        }
        self.perf_montre = vu;
        let b = self.taille();
        let fg = self.look().fg;
        let larg = self.canvas.w;
        let mut zone = RECT { left: i32::MAX, top: i32::MAX, right: 0, bottom: 0 };
        for (x, y, w, n, px) in &self.fonds {
            for (j, rangee) in px.chunks_exact(*w as usize).enumerate() {
                let d = ((y + j as i32) * larg + x) as usize;
                self.canvas.px[d..d + *w as usize].copy_from_slice(rangee);
            }
            let h = px.len() as i32 / w;
            if let Some(t) = self.tuiles.get(*n) {
                tuile(self.cote, &mut self.canvas, &mut self.text, t, (*x as f32, *y as f32, *w as f32, h as f32), b, fg);
            }
            zone = RECT { left: zone.left.min(*x), top: zone.top.min(*y), right: zone.right.max(x + w), bottom: zone.bottom.max(y + h) };
        }
        self.presenter_zone(zone);
    }

    /// Les couleurs choisies pour le fond du dock (les mêmes choix que l'îlot).
    fn look(&self) -> crate::ilot::Look {
        let c = config::get();
        crate::ilot::look_de(c.dock_couleur, c.dock_opacite, c.dock_effet, c.dock_transparence)
    }

    fn start_anim(&mut self) {
        if !self.timer_on {
            unsafe { SetTimer(self.hwnd, ANIM, 15, None) };
            self.timer_on = true;
        }
    }

    fn tick(&mut self) {
        let cfg = config::get();
        let target_hover = if self.mouse.is_some() { 1.0 } else { 0.0 };
        self.hover_t += (target_hover - self.hover_t) * 0.25;
        let hide = cfg.dock_auto && (!cfg.dock_auto_max || self.maximisee) && self.mouse.is_none() && self.left_at.is_none_or(|t| t.elapsed().as_millis() > 700);
        let target_hide = if hide { 1.0 } else { 0.0 };
        self.hide_t += (target_hide - self.hide_t) * 0.2;
        self.draw();
        let settled = (target_hover - self.hover_t).abs() < 0.01 && (target_hide - self.hide_t).abs() < 0.01;
        let waiting = cfg.dock_auto && self.mouse.is_none() && self.left_at.is_some_and(|t| t.elapsed().as_millis() <= 700);
        if settled && !waiting {
            self.hover_t = target_hover;
            self.hide_t = target_hide;
            self.draw();
            unsafe {
                let _ = KillTimer(self.hwnd, ANIM);
            }
            self.timer_on = false;
        }
    }

    /// Taille d'une icône, réduite si tout ne tient pas sur l'écran. La loupe allonge le dock
    /// d'une icône et demie : sa place est comptée, sinon les deux bouts sortiraient de l'écran.
    fn taille(&self) -> f32 {
        let loupe = if config::get().dock_loupe { 1.6 } else { 0.0 };
        let unites: f32 = self.items.iter().map(|i| i.kind.longueur(self.cote.vertical())).sum::<f32>() + (self.items.len() as f32 + 1.0) * 0.2 + loupe;
        (config::get().dock_taille as f32 * self.s).min((self.long() - 16.0 * self.s) / unites.max(1.0))
    }

    /// Milieu de l'icône Démarrer au repos (sans la loupe), depuis le bord gauche de l'écran.
    fn centre_demarrer(&self) -> f32 {
        let b = self.taille();
        match self.cote {
            DockCote::Gauche => return b / 2.0,
            DockCote::Droite => return (self.mon.right - self.mon.left) as f32 - b / 2.0,
            _ => {}
        }
        let gap = b * 0.2;
        let total: f32 = self.items.iter().map(|i| b * i.kind.longueur(false) + gap).sum::<f32>() + gap;
        (self.canvas.w as f32 - total) / 2.0 + gap + b / 2.0
    }

    /// Prépare la place du menu Démarrer, du côté de son icône. Vrai si elle vient de changer.
    fn suivre_demarrer(&self) -> bool {
        let c = config::get();
        c.dock_menu_suit && !c.lanceur && replacing() && demarrer::suivre(self.centre_demarrer(), (self.mon.right - self.mon.left) as f32, self.s)
    }

    /// Longueur de chaque élément (avec l'effet loupe) et longueur totale.
    fn layout(&self) -> (Vec<f32>, f32, f32) {
        let cfg = config::get();
        let b = self.taille();
        let gap = b * 0.2;
        let base: Vec<f32> = self.items.iter().map(|it| b * it.kind.longueur(self.cote.vertical())).collect();
        let base_total: f32 = base.iter().sum::<f32>() + (base.len() as f32 + 1.0) * gap;
        let mut x = (self.long() - base_total) / 2.0 + gap;
        let mut sizes = base.clone();
        for (i, it) in self.items.iter().enumerate() {
            if cfg.dock_loupe && it.kind.magnifies() && self.glisse.is_none() {
                if let Some(mx) = self.mouse {
                    let c = x + base[i] / 2.0;
                    let d = (mx - c) / (b * 1.7);
                    sizes[i] = b * (1.0 + 0.62 * (-d * d).exp() * self.hover_t);
                }
            }
            x += base[i] + gap;
        }
        let total: f32 = sizes.iter().sum::<f32>() + (sizes.len() as f32 + 1.0) * gap;
        (sizes, total, gap)
    }

    fn glyph(&mut self, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], op: f32) {
        let g = ch.to_string();
        let gw = self.icons_font.measure(&g, px);
        let asc = self.icons_font.ascent(px);
        let all = |_: i32, _: i32| true;
        self.icons_font.draw(&mut self.canvas, cx - gw / 2.0, cy - asc + px / 2.0, &g, px, rgb, op, &all);
    }

    /// Tout ce qui se voit au repos, en un nombre. (Les valeurs des tuiles de performances n'en
    /// sont pas : `animer_perf` les redessine à part.)
    fn empreinte(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (&self.clock, reglages::accent(), self.win, self.hidden_fs).hash(&mut h);
        let devant = unsafe { GetForegroundWindow() };
        for it in &self.items {
            std::mem::discriminant(&it.kind).hash(&mut h);
            (&it.name, it.icon.as_ref().map(Arc::as_ptr)).hash(&mut h);
            match &it.badge {
                None => 0u8.hash(&mut h),
                Some(Pastille::Point) => 1u8.hash(&mut h),
                Some(Pastille::Nombre(n)) => (2u8, n).hash(&mut h),
                Some(Pastille::Icone(i)) => (3u8, Arc::as_ptr(i)).hash(&mut h),
            }
            match &it.kind {
                Kind::App { key, wins, .. } => (key, wins.is_empty(), wins.contains(&devant), wins.iter().all(|w| unsafe { IsIconic(*w).as_bool() })).hash(&mut h),
                Kind::Perf(n, l) => (n, l.to_bits()).hash(&mut h),
                Kind::TrayVol => media::volume().is_some_and(|v| v.1).hash(&mut h),
                _ => {}
            }
        }
        h.finish()
    }

    /// Redessine si quelque chose a changé depuis la dernière image.
    fn draw_si_change(&mut self) {
        let e = self.empreinte();
        let pareil = self.montre.as_ref().is_some_and(|m| m.1 == e && Arc::ptr_eq(&m.0, &config::get()));
        if !pareil {
            self.draw();
        } else if !self.tuiles.is_empty() && self.fonds.is_empty() && !self.timer_on && self.hide_t < 0.02 {
            self.draw(); // les tuiles n'ont pas pu être préparées (dock qui revenait)
        }
    }

    fn draw(&mut self) {
        self.montre = Some((config::get(), self.empreinte()));
        let cfg = config::get();
        let s = self.s;
        let lk = self.look();
        let b = self.taille();
        let (cw, ch) = (self.canvas.w as f32, self.canvas.h as f32);
        let (cote, long) = (self.cote, self.long());
        let r4 = |a: f32, la: f32, d: f32, ld: f32| cadre_de(cote, cw, ch, a, la, d, ld);
        self.canvas.px.fill(0);
        self.rects.clear();
        self.fonds.clear();
        self.forme = None;
        let (sizes, total, gap) = self.layout();
        let pad = b * 0.16;
        let slide = self.hide_t * (b + pad * 2.0 + 14.0 * s);
        let bg_h = b + pad * 2.0;
        // Du bord de l'écran au fond du dock (négatif : il glisse dehors).
        let bg_d = 8.0 * s - slide;
        let debut = (long - total) / 2.0;
        if !self.hwnd.is_invalid() {
            let visible = ((8.0 * s + bg_h) * (1.0 - self.hide_t)).round() as i32;
            noter_place(&self.ecran, (cote, if cote == DockCote::Bas { 0 } else { visible }));
        }
        if cfg.dock_auto {
            // En haut, l'îlot est posé devant : la bande dépasse de chaque côté.
            let l = if cote == DockCote::Haut { total.max(760.0 * s).min(cw * 0.8) } else { total };
            plein(&mut self.canvas, r4((long - l) / 2.0, l, 0.0, 4.0 * s), 0.0, [0, 0, 0], 1.5 / 255.0);
        }
        if self.hide_t > 0.98 {
            self.present();
            return;
        }
        plein(&mut self.canvas, r4(debut - 1.0, total + 2.0, bg_d - 1.0, bg_h + 2.0), bg_h * 0.32 + 1.0, [255, 255, 255], 0.16 * lk.reste);
        let fond = r4(debut, total, bg_d, bg_h);
        plein(&mut self.canvas, fond, bg_h * 0.32, lk.bg, lk.alpha);
        if lk.effet == Effet::VerreTransparent {
            self.canvas.reflet_forme(fond.0, fond.1, fond.2, fond.3, bg_h * 0.32, lk.reste);
        }
        self.forme = Some((fond.0, fond.1, fond.2, fond.3, bg_h * 0.32));
        let mut a = debut + gap;
        let accent = reglages::accent();
        // Sur un fond clair, les signes et le texte deviennent sombres.
        let clair = lk.fg[0] < 128;
        let white = lk.fg;
        let pastille = if clair { [255, 255, 255] } else { [36, 36, 44] };
        let all = |_: i32, _: i32| true;
        let hover_i = self.mouse.and_then(|mx| {
            let mut xx = debut + gap;
            sizes.iter().position(|sz| {
                let hit = mx >= xx - gap / 2.0 && mx < xx + sz + gap / 2.0;
                xx += sz + gap;
                hit
            })
        });
        let fg_win = unsafe { GetForegroundWindow() };
        // L'étiquette de l'élément survolé cacherait le bas d'un panneau ou d'un aperçu.
        let apercu_ouvert = apercu::ouvert() || panneau::ouvert();
        let items = self.items.clone();
        let mut prev_section = 0;
        for (i, it) in items.iter().enumerate() {
            let sz = sizes[i];
            // L'icône (carrée), et toute l'épaisseur du dock à cet endroit.
            let (x, y, ..) = r4(a, sz, bg_d + pad, sz);
            let zone = r4(a, sz, bg_d, bg_h);
            let (zx, zy) = (zone.0 + zone.2 / 2.0, zone.1 + zone.3 / 2.0);
            // Séparateurs entre les sections (gardées | corbeille | ouvertes | réduites | mesures | notification).
            let section = match it.kind {
                Kind::Start | Kind::App { pinned: true, .. } => 0,
                Kind::Trash | Kind::Downloads | Kind::Dossier { .. } => 1,
                Kind::App { .. } => 2,
                Kind::Minimized(_) => 3,
                Kind::Perf(..) => 4,
                _ => 5,
            };
            if section != prev_section {
                plein(&mut self.canvas, r4(a - gap / 2.0 - 0.6 * s, 1.2 * s, bg_d + pad, b), 0.0, lk.fg, 0.22);
                prev_section = section;
            }
            if hover_i == Some(i) && !it.kind.magnifies() {
                plein(&mut self.canvas, r4(a - 3.0 * s, sz + 6.0 * s, bg_d + pad * 0.6, bg_h - pad * 1.2), 8.0 * s, lk.fg, 0.12);
            }
            let dragged = self.glisse.as_ref().is_some_and(|g| g.idx == i);
            if matches!(self.depot, Depot::Dossier(n) | Depot::Ouvrir(n) if n == i) {
                // Les fichiers glissés iront dans ce dossier, ou seront ouverts par cette appli.
                let m = 4.0 * s;
                self.canvas.fill_round_rect(x - m, y - m, sz + 2.0 * m, sz + 2.0 * m, sz * 0.2, accent, 0.75);
            }
            match &it.kind {
                Kind::App { .. } | Kind::Dossier { .. } if dragged => {
                    // Place laissée libre : l'icône suit la souris (dessinée plus bas, par-dessus).
                    self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.24, lk.fg, 0.10);
                }
                Kind::Start => {
                    let q = sz * 0.36;
                    let g = sz * 0.06;
                    let (ox, oy) = (x + (sz - 2.0 * q - g) / 2.0, y + (sz - 2.0 * q - g) / 2.0);
                    self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.24, pastille, 0.9);
                    for (a, c) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                        self.canvas.fill_round_rect(ox + a * (q + g), oy + c * (q + g), q, q, q * 0.12, accent, 1.0);
                    }
                }
                Kind::Downloads => {
                    if it.icon.is_some() {
                        self.app_icon(it, x, y, sz);
                    } else {
                        self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.24, if clair { pastille } else { [58, 58, 66] }, 0.9);
                        self.glyph('\u{E896}', x + sz / 2.0, y + sz / 2.0, sz * 0.46, white, 1.0);
                    }
                }
                Kind::Dossier { .. } => self.app_icon(it, x, y, sz),
                Kind::Trash if it.icon.is_some() => self.app_icon(it, x, y, sz),
                Kind::Trash => {
                    self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.24, if clair { pastille } else { [58, 58, 66] }, 0.9);
                    self.glyph('\u{E74D}', x + sz / 2.0, y + sz / 2.0, sz * 0.46, white, 1.0);
                }
                Kind::App { wins, .. } => {
                    self.app_icon(it, x, y, sz);
                    if !wins.is_empty() {
                        // Point entre l'appli ouverte et le bord de l'écran ; plus large si elle est devant,
                        // pâle si toutes ses fenêtres sont réduites.
                        let active = wins.contains(&fg_win);
                        let reduced = wins.iter().all(|h| unsafe { IsIconic(*h).as_bool() });
                        let r = 2.4 * s;
                        let dw = if active { 10.0 * s } else { 4.8 * s };
                        let op = if reduced { 0.35 } else if active { 1.0 } else { 0.75 };
                        plein(&mut self.canvas, r4(a + sz / 2.0 - dw / 2.0, dw, bg_d + pad * 0.55 - r, r * 2.0), r, lk.fg, op);
                    }
                }
                Kind::Minimized(_) => {
                    // Icône un peu plus petite, sur une vignette, avec un trait « réduite ».
                    self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.2, lk.fg, 0.10);
                    let isz = sz * 0.72;
                    self.app_icon(it, x + (sz - isz) / 2.0, y + (sz - isz) / 2.0, isz);
                    self.canvas.fill_round_rect(x + sz * 0.3, y + sz - 5.0 * s, sz * 0.4, 2.4 * s, 1.2 * s, lk.fg, 0.8);
                }
                Kind::Perf(n, _) => {
                    let (fx, fy) = (zone.0.round() as i32, zone.1.round() as i32);
                    let (fw, fh) = (zone.2.ceil() as i32, zone.3.ceil() as i32);
                    let larg = self.canvas.w;
                    // (Pas pendant que le dock glisse hors de l'écran.)
                    if fx >= 0 && fy >= 0 && fw > 0 && fh > 0 && fx + fw <= larg && fy + fh <= self.canvas.h {
                        let fond = (fy..fy + fh).flat_map(|j| self.canvas.px[(j * larg + fx) as usize..(j * larg + fx + fw) as usize].to_vec()).collect();
                        self.fonds.push((fx, fy, fw, *n, fond));
                    }
                    if let Some(t) = self.tuiles.get(*n) {
                        tuile(cote, &mut self.canvas, &mut self.text, t, (fx as f32, fy as f32, fw as f32, fh as f32), b, lk.fg);
                    }
                }
                Kind::TrayChevron => self.glyph(match cote {
                    DockCote::Bas => '\u{E70E}',
                    DockCote::Haut => '\u{E70D}',
                    DockCote::Gauche => '\u{E76C}',
                    DockCote::Droite => '\u{E76B}',
                }, zx, zy, b * 0.26, white, 0.9),
                Kind::TrayNet => self.glyph('\u{E701}', zx, zy, b * 0.3, white, 0.95),
                Kind::TrayVol => {
                    let mute = media::volume().is_some_and(|v| v.1);
                    self.glyph(if mute { '\u{E74F}' } else { '\u{E767}' }, zx, zy, b * 0.3, white, 0.95);
                }
                Kind::TrayLangue(t) => {
                    let fs = b * 0.235;
                    let tw = self.text.measure(t, fs);
                    self.text.draw(&mut self.canvas, zx - tw / 2.0, zy - self.text.ascent(fs) * 0.64, t, fs, white, 0.95, &all);
                }
                Kind::TrayClock => {
                    let (time, date) = self.clock.split_once('|').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
                    let fs = b * 0.27;
                    let tw = self.text.measure(&time, fs);
                    self.text.draw(&mut self.canvas, zx - tw / 2.0, zy - fs * 1.12, &time, fs, white, 1.0, &all);
                    let ds = b * 0.21;
                    let ds = ds * ((zone.2 - 4.0 * s) / self.regular.measure(&date, ds).max(1.0)).min(1.0);
                    let dw = self.regular.measure(&date, ds);
                    self.regular.draw(&mut self.canvas, zx - dw / 2.0, zy + 1.0 * s, &date, ds, white, 0.75, &all);
                }
                Kind::ShowDesktop => {
                    plein(&mut self.canvas, r4(a + sz / 2.0 - 0.6 * s, 1.2 * s, bg_d + pad, b), 0.0, lk.fg, 0.3);
                }
            }
            if let (Some(p), false) = (&it.badge, dragged) {
                self.pastille(p, x, y, sz, matches!(it.kind, Kind::Trash));
            }
            self.rects.push(if it.kind.magnifies() { (x, y, sz, sz) } else { zone });
            // Nom à côté de l'élément survolé.
            if hover_i == Some(i) && self.hover_t > 0.5 && !it.name.is_empty() && !apercu_ouvert && self.glisse.is_none() {
                let fs = 12.0 * s;
                let name = if it.name.chars().count() > 60 { format!("{}…", it.name.chars().take(60).collect::<String>()) } else { it.name.clone() };
                let name = match self.depot {
                    Depot::Non => name,
                    Depot::Garder => tr("Garder dans le dock", "Keep in dock").to_string(),
                    Depot::Dossier(_) => format!("{} {name}", tr("Ranger dans", "Move to")),
                    Depot::Ouvrir(_) => format!("{} {name}", tr("Ouvrir avec", "Open with")),
                };
                // Du côté du bureau, après l'icône agrandie.
                let d = bg_d + (sz + pad).max(bg_h) + 8.0 * s;
                let (name, max) = if cote.vertical() { (apercu::raccourcir(&mut self.text, &name, fs, cw - d - 24.0 * s), ch - 26.0 * s) } else { (name, cw) };
                let tw = self.text.measure(&name, fs);
                let (lx, ly, lw, lh) = if cote.vertical() {
                    r4((a + sz / 2.0 - 11.0 * s).clamp(4.0, max.max(4.0)), 22.0 * s, d, tw + 18.0 * s)
                } else {
                    r4((a + sz / 2.0 - tw / 2.0 - 9.0 * s).clamp(4.0, (max - tw - 22.0 * s).max(4.0)), tw + 18.0 * s, d, 22.0 * s)
                };
                self.canvas.fill_round_rect(lx, ly, lw, lh, 7.0 * s, [28, 28, 34], 0.92);
                self.text.draw(&mut self.canvas, lx + 9.0 * s, ly + 3.5 * s, &name, fs, [245, 245, 248], 1.0, &all);
            }
            a += sz + gap;
        }
        // L'icône qu'on déplace, soulevée, par-dessus les autres.
        if let Some(g) = self.glisse.clone() {
            if let Some(it) = items.get(g.idx) {
                let sz = sizes[g.idx] * 1.1;
                let (gx, gy, ..) = r4((g.x - g.dx).clamp(0.0, (long - sz).max(0.0)), sz, bg_d + pad + 8.0 * s, sz);
                self.canvas.fill_round_rect(gx - 2.0 * s, gy + sz * 0.1, sz + 4.0 * s, sz, sz * 0.24, [0, 0, 0], 0.28);
                self.app_icon(it, gx, gy, sz);
            }
        }
        self.present();
    }

    /// La souris bouge pendant que le bouton est enfoncé sur une appli : début ou suite d'un
    /// glissement. Les icônes de la même rangée (gardées / ouvertes) se décalent au fur et à
    /// mesure. (`x` : la souris, le long du dock.) Renvoie vrai si un glissement est en cours (la fenêtre est alors redessinée).
    fn glisser(&mut self, x: f32) -> bool {
        let Some((i, x0)) = self.appui else { return false };
        if self.glisse.is_none() {
            if (x - x0).abs() < 6.0 * self.s {
                return false;
            }
            let bord = self.rects.get(i).map(|r| self.etendue(*r).0).unwrap_or(x0);
            self.glisse = Some(Glisse { idx: i, x, dx: x0 - bord });
            self.vise = None;
            apercu::fermer();
            self.start_anim();
        }
        let Some(mut g) = self.glisse.clone() else { return false };
        g.x = x;
        let rangee = self.items.get(g.idx).and_then(|it| it.kind.rangee());
        let largeur = self.rects.get(g.idx).map(|r| self.etendue(*r).1).unwrap_or(0.0);
        let centre = x - g.dx + largeur / 2.0;
        // L'icône voisine dont le centre est le plus proche de l'icône déplacée, dans la même rangée.
        let mut cible = g.idx;
        let mut dist = f32::MAX;
        for (j, it) in self.items.iter().enumerate() {
            if let (true, Some(r)) = (it.kind.rangee() == rangee, self.rects.get(j)) {
                let (debut, l) = self.etendue(*r);
                let d = (debut + l / 2.0 - centre).abs();
                if d < dist {
                    dist = d;
                    cible = j;
                }
            }
        }
        if cible != g.idx {
            let it = self.items.remove(g.idx);
            self.items.insert(cible, it);
            g.idx = cible;
        }
        self.glisse = Some(g);
        self.draw();
        true
    }

    /// Le bouton est relâché. Si une icône était déplacée : mémorise le nouvel ordre
    /// (écran, clés des applis et dossiers gardés dans l'ordre) ; l'ordre des applis ouvertes
    /// reste en mémoire pour la session.
    fn relacher(&mut self) -> Option<(String, Vec<String>)> {
        self.appui = None;
        self.glisse.take()?;
        let mut gardees = Vec::new();
        let mut ouvertes = Vec::new();
        for it in &self.items {
            match &it.kind {
                Kind::App { key, pinned: false, .. } => ouvertes.push(key.clone()),
                Kind::App { key, .. } | Kind::Dossier { key, .. } => gardees.push(key.clone()),
                _ => {}
            }
        }
        self.ordre = ouvertes;
        self.draw();
        Some((self.ecran.clone(), gardees))
    }

    /// Pastille en haut à droite de l'icône (grise pour la Corbeille : rien d'urgent).
    fn pastille(&mut self, p: &Pastille, x: f32, y: f32, sz: f32, calme: bool) {
        let s = self.s;
        let all = |_: i32, _: i32| true;
        let coul = if calme { [110, 110, 122] } else { [232, 52, 52] };
        match p {
            Pastille::Nombre(n) => {
                let t = if *n > 999 { "999+".to_string() } else { n.to_string() };
                let h = (sz * 0.36).max(13.0 * s);
                let fs = h * 0.72;
                let tw = self.text.measure(&t, fs);
                let w = (tw + h * 0.6).max(h);
                let (px, py) = (x + sz - w + 4.0 * s, y - 4.0 * s);
                self.canvas.fill_round_rect(px - 1.5 * s, py - 1.5 * s, w + 3.0 * s, h + 3.0 * s, h / 2.0 + 1.5 * s, [22, 22, 28], 0.9);
                self.canvas.fill_round_rect(px, py, w, h, h / 2.0, coul, 1.0);
                let asc = self.text.ascent(fs);
                self.text.draw(&mut self.canvas, px + (w - tw) / 2.0, py + h / 2.0 - asc * 0.65, &t, fs, [255, 255, 255], 1.0, &all);
            }
            Pastille::Icone(img) => {
                let d = sz * 0.42;
                self.canvas.draw_image(img, (x + sz - d + 3.0 * s) as i32, (y + sz - d + 3.0 * s) as i32, d as i32, 1.0, &all);
            }
            Pastille::Point => {
                let d = (sz * 0.24).max(9.0 * s);
                self.canvas.fill_round_rect(x + sz - d + 1.0 * s, y - 2.0 * s, d + 3.0 * s, d + 3.0 * s, (d + 3.0 * s) / 2.0, [22, 22, 28], 0.9);
                self.canvas.fill_round_rect(x + sz - d + 2.5 * s, y - 0.5 * s, d, d, d / 2.0, [255, 149, 0], 1.0);
            }
        }
    }

    /// Point de l'écran juste à côté d'un élément : là où s'ouvrent aperçus et panneaux.
    fn ancre(&self, i: usize) -> Option<(i32, i32)> {
        let r = *self.rects.get(i)?;
        let (debut, l) = self.etendue(r);
        let (x, y) = self.point(debut + l / 2.0, self.profondeur(r).max(self.taille() * 1.32 + 8.0 * self.s));
        Some((self.win.0 + x as i32, self.win.1 + y as i32))
    }

    fn app_icon(&mut self, it: &Item, x: f32, y: f32, sz: f32) {
        let all = |_: i32, _: i32| true;
        match &it.icon {
            Some(img) => {
                self.canvas.draw_image(img, x as i32, y as i32, sz as i32, 1.0, &all);
                if let (Kind::Dossier { commun: true, .. }, Some(c)) = (&it.kind, it.name.chars().find(|c| c.is_alphanumeric())) {
                    // Deux dossiers jaunes se ressemblent : l'initiale les distingue.
                    let (l, fs) = (c.to_uppercase().to_string(), sz * 0.36);
                    let lw = self.text.measure(&l, fs);
                    self.text.draw(&mut self.canvas, x + (sz - lw) / 2.0, y + sz * 0.33, &l, fs, [122, 82, 8], 0.85, &all);
                }
            }
            None => {
                self.canvas.fill_round_rect(x, y, sz, sz, sz * 0.24, [70, 70, 80], 0.9);
                let l = it.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let fs = sz * 0.45;
                let lw = self.text.measure(&l, fs);
                self.text.draw(&mut self.canvas, x + (sz - lw) / 2.0, y + sz * 0.22, &l, fs, [255, 255, 255], 1.0, &all);
            }
        }
    }

    /// Envoie à Windows seulement un rectangle de l'image (les petites icônes animées).
    fn presenter_zone(&mut self, z: RECT) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let z = RECT { left: z.left.max(0), top: z.top.max(0), right: z.right.min(w), bottom: z.bottom.min(h) };
        unsafe {
            if self.surface.bits.is_null() || self.canvas.px.len() != (w * h) as usize || z.right <= z.left {
                return;
            }
            let n = (z.right - z.left) as usize;
            for y in z.top..z.bottom {
                let d = (y * w + z.left) as usize;
                std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr().add(d), self.surface.bits.add(d), n);
            }
            let (dst, src, sz) = (POINT { x: self.win.0, y: self.win.1 }, POINT::default(), SIZE { cx: w, cy: h });
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                pptDst: &dst,
                psize: &sz,
                hdcSrc: self.surface.dc,
                pptSrc: &src,
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: &z,
                ..Default::default()
            };
            if UpdateLayeredWindowIndirect(self.hwnd, &info).as_bool() {
                return;
            }
        }
        self.present();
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
        let c = config::get();
        crate::verre::poser(self.hwnd, c.dock_effet, config::reste(c.dock_transparence), self.forme.as_slice());
    }

    /// Le dossier d'une icône du dock.
    fn dossier_de(&self, i: usize) -> Option<PathBuf> {
        match &self.items.get(i)?.kind {
            Kind::Dossier { path, .. } => Some(path.clone()),
            Kind::Downloads => stash::telechargements_dir(),
            _ => None,
        }
    }

    /// L'icône visée par un fichier lâché ici : il faut viser son milieu, les bords servent à
    /// poser quelque chose à côté.
    fn milieu(&self, x: f32, y: f32) -> Option<usize> {
        let i = self.item_at(x, y)?;
        let (debut, l) = self.etendue(*self.rects.get(i)?);
        let a = self.place(x, y)?;
        (a >= debut + l * 0.12 && a < debut + l * 0.88).then_some(i)
    }

    /// Le dossier où irait un fichier lâché ici.
    fn dossier_vise(&self, x: f32, y: f32) -> Option<usize> {
        self.milieu(x, y).filter(|i| matches!(self.items[*i].kind, Kind::Dossier { .. } | Kind::Downloads))
    }

    /// L'appli où irait un fichier lâché ici : rang, clé, programme, fenêtres.
    fn appli_visee(&self, x: f32, y: f32) -> Option<(usize, String, PathBuf, Vec<HWND>)> {
        let i = self.milieu(x, y)?;
        match &self.items[i].kind {
            Kind::App { key, path, wins, ailleurs, .. } => Some((i, key.clone(), path.clone(), if wins.is_empty() { ailleurs.clone() } else { wins.clone() })),
            _ => None,
        }
    }

    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        let a = if self.cote.vertical() { y } else { x };
        let d = self.profondeur((x, y, 0.0, 0.0));
        // Un clic tout au bord de l'écran compte aussi : c'est l'endroit le plus facile à viser.
        self.rects.iter().position(|r| {
            let epaisseur = if self.cote.vertical() { r.2 } else { r.3 };
            let haut = self.profondeur(*r);
            self.sur(*r, a, 4.0) && d <= haut + 6.0 && d > haut - epaisseur - 14.0
        })
    }
}

type R4 = (f32, f32, f32, f32);

/// Un rectangle contre un bord de l'image : `a` et `la` le long du dock, `d` et `ld` depuis le
/// bord de l'écran.
fn cadre(cote: DockCote, c: &Canvas, a: f32, la: f32, d: f32, ld: f32) -> R4 {
    cadre_de(cote, c.w as f32, c.h as f32, a, la, d, ld)
}

fn cadre_de(cote: DockCote, cw: f32, ch: f32, a: f32, la: f32, d: f32, ld: f32) -> R4 {
    match cote {
        DockCote::Bas => (a, ch - d - ld, la, ld),
        DockCote::Haut => (a, d, la, ld),
        DockCote::Gauche => (d, a, ld, la),
        DockCote::Droite => (cw - d - ld, a, ld, la),
    }
}

fn plein(c: &mut Canvas, r: R4, rayon: f32, rgb: [u8; 3], op: f32) {
    c.fill_round_rect(r.0, r.1, r.2, r.3, rayon, rgb, op);
}

/// Une mesure du PC, dans sa place du dock.
fn tuile(cote: DockCote, c: &mut Canvas, text: &mut Text, t: &perf::Tuile, r: R4, b: f32, fg: [u8; 3]) {
    if cote.vertical() {
        perf::tuile_dock_verticale(c, text, t, r.0 + r.2 / 2.0, r.1, b, fg);
    } else {
        perf::tuile_dock(c, text, t, r.0, r.1 + r.3 / 2.0, b, fg);
    }
}

// ---------------------------------------------------------------------------
// Actions

/// Met une fenêtre devant. Windows ne l'accepte que d'un programme qui vient d'agir sur
/// l'entrée : un événement de souris vide suffit. (Surtout pas la touche Alt : la fenêtre
/// qui arrive devant la reçoit et ouvre son menu, ou montre les raccourcis d'Office.)
pub(crate) fn activate(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let vide = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        SendInput(&[vide], std::mem::size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(h);
        // Refusé quand même (fenêtre d'une autre appli au premier plan, jeu...) :
        // on se branche un instant sur le fil de la fenêtre de devant.
        let fg = GetForegroundWindow();
        if fg != h {
            use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
            let lui = GetWindowThreadProcessId(fg, None);
            let moi = GetCurrentThreadId();
            let lie = lui != 0 && lui != moi && AttachThreadInput(moi, lui, true).as_bool();
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            if lie {
                let _ = AttachThreadInput(moi, lui, false);
            }
        }
    }
}

/// Le nom d'un dossier dans les réglages (pour son tri).
fn cle_dossier(k: &Kind) -> String {
    match k {
        Kind::Dossier { path, .. } if !est_dossier(&path.to_string_lossy()) => format!("{}\\", path.display()),
        Kind::Dossier { path, .. } => path.display().to_string(),
        _ => pile::TELECHARGEMENTS.to_string(),
    }
}

/// Des fichiers passent au-dessus du dock : il se montre, et indique ce qu'il en ferait.
fn survol_depot(hwnd: HWND, p: Option<(i32, i32)>) -> Option<DROPEFFECT> {
    let _p = pour(hwnd);
    let appli = p.and_then(|(x, y)| with(|d| d.appli_visee(x as f32, y as f32)).flatten());
    // Une seule question par appli : lire un raccourci à chaque mouvement serait lent.
    // (Hors de `with` : Windows peut nous envoyer des messages pendant ce temps.)
    let nouvelle = appli.as_ref().filter(|a| with(|d| d.essai.as_ref().is_some_and(|e| e.0 == a.1)) == Some(false));
    let essai = nouvelle.map(|a| (a.1.clone(), ouvrir_avec::moyen(&a.1, &a.2, &crate::glisser::chemins(), lnk_target)));
    with(|d| {
        if p.is_none() {
            d.essai = None;
        } else if essai.is_some() {
            d.essai = essai;
        }
        let peut = |a: &(usize, String, PathBuf, Vec<HWND>)| d.essai.as_ref().is_some_and(|e| e.0 == a.1 && e.1.is_some());
        d.depot = match (p, &appli) {
            (None, _) => Depot::Non,
            (_, Some(a)) if peut(a) => Depot::Ouvrir(a.0),
            (Some((x, y)), _) => d.dossier_vise(x as f32, y as f32).map_or(Depot::Garder, Depot::Dossier),
        };
        // Attendre au-dessus d'une appli ouverte la montre, pour y lâcher les fichiers.
        let ouverte = appli.filter(|a| !a.3.is_empty());
        if ouverte.as_ref().map(|a| &a.1) != d.ressort.as_ref().map(|r| &r.0) {
            d.ressort = ouverte.map(|a| (a.1, a.3, 0));
            unsafe {
                if d.ressort.is_some() {
                    SetTimer(hwnd, RESSORT, 800, None);
                } else {
                    let _ = KillTimer(hwnd, RESSORT);
                }
            }
        }
        d.mouse = p.and_then(|p| d.place(p.0 as f32, p.1 as f32));
        d.left_at = d.mouse.is_none().then(Instant::now);
        d.start_anim();
        match d.depot {
            Depot::Dossier(_) => Some(DROPEFFECT_MOVE),
            Depot::Ouvrir(_) => Some(DROPEFFECT_COPY),
            _ => None,
        }
    })
    .flatten()
}

/// La fenêtre à montrer maintenant, et s'il faudra passer à la suivante.
fn detendre(d: &mut Dock) -> Option<(HWND, bool)> {
    let (_, wins, n) = d.ressort.as_mut()?;
    let h = *wins.get(*n % wins.len())?;
    *n += 1;
    Some((h, wins.len() > 1))
}

fn click(hwnd: HWND, i: usize) {
    let Some(it) = with(|d| d.items.get(i).cloned()).flatten() else { return };
    apercu::fermer();
    match it.kind {
        Kind::Start => {
            let cible = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if config::get().lanceur {
                return crate::lanceur::basculer(cible);
            }
            let change = with(|d| d.suivre_demarrer()).unwrap_or(false);
            demarrer::ouvrir(cible, change);
        }
        Kind::Trash => {
            extras::run("shell:RecycleBinFolder");
        }
        Kind::Dossier { .. } | Kind::Downloads => {
            let Some((path, ancre)) = with(|d| d.dossier_de(i).zip(d.ancre(i))).flatten() else { return };
            if config::get().dock_pile {
                panneau::basculer_dossier(&path, &cle_dossier(&it.kind), &it.name, ancre.0, ancre.1);
            } else {
                stash::open(&path);
            }
        }
        Kind::Perf(..) => {
            extras::run("taskmgr.exe");
        }
        Kind::Minimized(h) => activate(h),
        Kind::TrayChevron | Kind::TrayNet | Kind::TrayVol | Kind::TrayClock => {
            let genre = match it.kind {
                Kind::TrayChevron => Genre::Icones,
                Kind::TrayNet => Genre::Reseau,
                Kind::TrayVol => Genre::Volume,
                _ => Genre::Agenda,
            };
            if let Some((ax, ay)) = with(|d| d.ancre(i)).flatten() {
                panneau::basculer(genre, ax, ay);
            }
        }
        Kind::TrayLangue(_) => choisir_langue(),
        Kind::ShowDesktop => extras::keys(&[VK_WIN, b'D' as u16]),
        Kind::App { path, wins, ailleurs, .. } => {
            if let (true, Some(h)) = (wins.is_empty(), ailleurs.first()) {
                // Déjà ouverte sur un autre écran : on y va, sans la lancer deux fois.
                activate(*h);
            } else if wins.is_empty() {
                stash::open(&path);
            } else if wins.len() == 1 {
                unsafe {
                    let fg = GetForegroundWindow();
                    if fg == wins[0] && !IsIconic(fg).as_bool() {
                        let _ = ShowWindow(fg, SW_MINIMIZE);
                    } else {
                        activate(wins[0]);
                    }
                }
            } else {
                // Plusieurs fenêtres : on choisit laquelle (comme les aperçus de la barre).
                let fg = unsafe { GetForegroundWindow() };
                let mut e: Vec<(u32, String, bool)> = wins.iter().enumerate().map(|(n, h)| (100 + n as u32, win_title(*h), *h == fg)).collect();
                e.push((0, String::new(), false));
                e.push((1, tr("Tout réduire", "Minimize all").into(), false));
                e.push((2, tr("Tout ramener", "Restore all").into(), false));
                match show_checked(hwnd, &e) {
                    1 => {
                        for h in &wins {
                            unsafe {
                                let _ = ShowWindow(*h, SW_MINIMIZE);
                            }
                        }
                    }
                    2 => {
                        for h in wins.iter().rev() {
                            activate(*h);
                        }
                    }
                    n @ 100.. => {
                        if let Some(h) = wins.get((n - 100) as usize) {
                            activate(*h);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    recomposer();
}

fn menu(hwnd: HWND, i: usize) {
    let Some((it, ecran)) = with(|d| d.items.get(i).cloned().map(|it| (it, d.ecran.clone()))).flatten() else { return };
    apercu::fermer();
    let settings = (9, tr("Réglages du dock…", "Dock settings…").to_string(), false);
    let mut e: Vec<(u32, String, bool)> = Vec::new();
    match &it.kind {
        Kind::App { path, pinned, wins, key, .. } => {
            let (path, pinned, wins, key) = (path.clone(), *pinned, wins.clone(), key.clone());
            // Éléments récents de l'appli (sa liste de raccourcis), si Windows connaît son identifiant.
            let recents: Vec<appmenu::Recent> = wins.first().and_then(|h| appmenu::app_id(*h)).map(|id| appmenu::recents(&id, 8)).unwrap_or_default();
            let noms_recents: Vec<String> = recents.iter().map(|r| label_menu(&r.nom)).collect();
            let titres: Vec<String> = wins.iter().take(6).map(|h| label_menu(&win_title(*h))).collect();
            let cmds: Vec<Vec<(&'static str, bool)>> = wins.iter().take(6).map(|h| appmenu::commandes(*h)).collect();
            let mut m: Vec<Entry> = Vec::new();
            if !recents.is_empty() {
                m.push(Entry::Off(tr("Récents", "Recent")));
                for (i, n) in noms_recents.iter().enumerate() {
                    m.push(Entry::Item(1000 + i as u32, n, false));
                }
                m.push(Entry::Sep);
            }
            if !key.starts_with("pwa:") {
                m.push(Entry::Item(1, tr("Nouvelle fenêtre", "New window"), false));
            }
            // Appli web : on garde son raccourci (celui qui la lance), pas le navigateur. Appli du
            // Store : son identifiant, pas la fenêtre de Windows qui la contient.
            let store = key.strip_prefix("uwp:").filter(|i| i.contains('!') && stash::appli_existe(i)).map(|i| PathBuf::from(epingle_store(i)));
            let a_garder = store.or_else(|| key.strip_prefix("pwa:").and_then(raccourci_appli_web));
            let epinglable = !(key.starts_with("uwp:") || key.starts_with("pwa:")) || a_garder.is_some();
            if epinglable {
                m.push(Entry::Item(2, if pinned { tr("Retirer du dock", "Remove from dock") } else { tr("Garder dans le dock", "Keep in dock") }, false));
            }
            if !wins.is_empty() {
                if !m.is_empty() {
                    m.push(Entry::Sep);
                }
                // Les commandes natives de chaque fenêtre (comme le menu système de Windows).
                for (wi, cm) in cmds.iter().enumerate() {
                    let sous: Vec<Entry> = cm.iter().enumerate().map(|(k, (nom, ok))| if *ok { Entry::Item(3000 + (wi * 10 + k) as u32, nom, false) } else { Entry::Off(nom) }).collect();
                    m.push(Entry::Sub(if wins.len() == 1 { tr("Fenêtre", "Window") } else { &titres[wi] }, sous));
                }
                m.push(Entry::Item(3, if wins.len() > 1 { tr("Fermer toutes les fenêtres", "Close all windows") } else { tr("Fermer", "Close") }, false));
            }
            m.push(Entry::Sep);
            m.push(Entry::Item(9, tr("Réglages du dock…", "Dock settings…"), false));
            match show_menu_bas(hwnd, &m) {
                n @ 1000..=1099 => {
                    if let Some(r) = recents.get((n - 1000) as usize) {
                        appmenu::ouvrir(r);
                    }
                }
                n @ 3000..=3999 => {
                    let (wi, k) = (((n - 3000) / 10) as usize, ((n - 3000) % 10) as usize);
                    if let (Some(h), Some(sc)) = (wins.get(wi), appmenu::SC.get(k)) {
                        appmenu::commande(*h, *sc);
                    }
                }
                1 => match key.strip_prefix("uwp:").filter(|i| i.contains('!')) {
                    Some(id) => stash::open(std::path::Path::new(&format!("shell:AppsFolder\\{id}"))),
                    None => stash::open(&path),
                },
                2 => {
                    let p = a_garder.as_ref().unwrap_or(&path).display().to_string();
                    changer_epingles(&ecran, |v| {
                        if pinned {
                            v.retain(|x| !x.eq_ignore_ascii_case(&p));
                        } else if !v.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                            v.push(p.clone());
                        }
                    });
                }
                3 => {
                    for h in wins {
                        unsafe {
                            let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                9 => reglages::open_tab(reglages::onglet::DOCK),
                _ => {}
            }
        }
        Kind::Minimized(h) => {
            let h = *h;
            e.push((1, tr("Ramener", "Restore").into(), false));
            e.push((3, tr("Fermer", "Close").into(), false));
            match show_checked(hwnd, &e) {
                1 => activate(h),
                3 => unsafe {
                    let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                _ => {}
            }
        }
        Kind::Perf(..) => {
            let mut m = perf::menu(100);
            m.push(Entry::Sep);
            m.push(Entry::Item(5, tr("Gestionnaire des tâches", "Task Manager"), false));
            m.push(Entry::Item(9, tr("Réglages des performances…", "Performance settings…"), false));
            match show_menu_bas(hwnd, &m) {
                5 => {
                    extras::run("taskmgr.exe");
                }
                9 => reglages::open_tab(reglages::onglet::PERF),
                n @ 100.. => {
                    if let Some(m) = perf::MESURES.get((n - 100) as usize) {
                        config::update(|c| perf::basculer(&mut c.perf_mesures, *m));
                        reglages::refresh();
                    }
                }
                _ => {}
            }
        }
        Kind::Dossier { .. } | Kind::Downloads => {
            let Some(path) = with(|d| d.dossier_de(i)).flatten() else { return };
            let cle = cle_dossier(&it.kind);
            let date = pile::par_date(&cle);
            let m = vec![
                Entry::Item(1, tr("Ouvrir dans l'Explorateur", "Open in File Explorer"), false),
                Entry::Sub(tr("Trier", "Sort"), vec![Entry::Item(3, tr("Par nom", "By name"), !date), Entry::Item(4, tr("Du plus récent au plus ancien", "Newest first"), date)]),
                Entry::Sep,
                Entry::Item(2, tr("Retirer du dock", "Remove from dock"), false),
                Entry::Item(8, tr("Ajouter un dossier…", "Add a folder…"), false),
                Entry::Sep,
                Entry::Item(9, tr("Réglages du dock…", "Dock settings…"), false),
            ];
            match show_menu_bas(hwnd, &m) {
                1 => stash::open(&path),
                2 if matches!(it.kind, Kind::Downloads) => {
                    config::update(|c| c.dock_telechargements = false);
                    reglages::refresh();
                }
                2 => {
                    changer_epingles(&ecran, |v| v.retain(|x| !x.eq_ignore_ascii_case(&cle)));
                }
                n @ (3 | 4) => pile::trier(&cle, n == 4),
                8 => choisir_dossier(hwnd, &ecran),
                9 => reglages::open_tab(reglages::onglet::DOCK),
                _ => {}
            }
        }
        Kind::Trash => {
            let pleine = pastilles::corbeille_pleine();
            let cachee = corbeille::icone_bureau_cachee();
            let (vider, restaurer) = (tr("Vider la Corbeille", "Empty Recycle Bin"), tr("Restaurer tous les éléments", "Restore all items"));
            let mut m: Vec<Entry> = vec![Entry::Item(1, tr("Ouvrir la Corbeille", "Open Recycle Bin"), false)];
            if pleine {
                m.push(Entry::Item(2, vider, false));
                m.push(Entry::Item(3, restaurer, false));
            } else {
                m.push(Entry::Off(vider));
                m.push(Entry::Off(restaurer));
            }
            if !crate::magasin::oui() {
                m.push(Entry::Sep);
                m.push(Entry::Item(4, tr("Cacher l'icône du bureau", "Hide the desktop icon"), cachee));
            }
            m.push(Entry::Sep);
            m.push(Entry::Item(9, tr("Réglages du dock…", "Dock settings…"), false));
            match show_menu_bas(hwnd, &m) {
                1 => {
                    extras::run("shell:RecycleBinFolder");
                }
                2 => corbeille::vider(),
                3 => corbeille::restaurer_tout(),
                4 => {
                    config::update(|c| c.corbeille_cachee = !cachee);
                    corbeille::cacher_icone_bureau(!cachee);
                }
                9 => reglages::open_tab(reglages::onglet::DOCK),
                _ => {}
            }
        }
        Kind::TrayLangue(_) => choisir_langue(),
        Kind::TrayClock => {
            e.push((4, tr("Régler la date et l'heure", "Adjust date and time").into(), false));
            e.push((0, String::new(), false));
            e.push(settings);
            match show_checked(hwnd, &e) {
                4 => extras::open_uri(w!("ms-settings:dateandtime")),
                9 => reglages::open_tab(reglages::onglet::DOCK),
                _ => {}
            }
        }
        _ => {
            e.push((5, tr("Gestionnaire des tâches", "Task Manager").into(), false));
            if replacing() {
                e.push((6, tr("Remettre la barre des tâches de Windows", "Bring back the Windows taskbar").into(), false));
            }
            e.push((0, String::new(), false));
            e.push(settings);
            e.push((7, tr("Masquer le dock", "Hide the dock").into(), false));
            match show_checked(hwnd, &e) {
                5 => {
                    extras::run("taskmgr.exe");
                }
                // Hors de la procédure de cette fenêtre, qui va être détruite.
                7 => {
                    config::update(|c| c.dock = false);
                    reglages::prevenir();
                    reglages::refresh();
                    return;
                }
                6 => {
                    config::update(|c| c.dock_barre = false);
                    config_changed();
                }
                9 => reglages::open_tab(reglages::onglet::DOCK),
                _ => {}
            }
        }
    }
    recomposer();
}

/// Texte d'un élément de menu : sans « & » (qui soulignerait une lettre) et pas trop long.
fn label_menu(s: &str) -> String {
    let s: String = s.chars().take(60).collect::<String>().replace('&', "&&");
    if s.is_empty() { "…".to_string() } else { s }
}

fn show_checked(hwnd: HWND, entries: &[(u32, String, bool)]) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, label, checked) in entries {
            if *id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let wl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(m, flags, *id as usize, PCWSTR(wl.as_ptr()));
            }
        }
        let (pt, alignement) = debut_menu();
        let _ = SetForegroundWindow(hwnd);
        let cmd = crate::menu::suivre(m, alignement, pt, hwnd);
        let _ = DestroyMenu(m);
        fin_menu(hwnd);
        cmd
    }
}

fn pt(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

/// La touche Windows ouvre le menu sur l'écran principal : hors de tout survol, c'est le dock
/// de cet écran qui décide de sa place.
fn suivre_demarrer_principal() {
    unsafe {
        let mut cls = [0u16; 40];
        let n = GetClassNameW(GetForegroundWindow(), &mut cls).max(0) as usize;
        if String::from_utf16_lossy(&cls[..n]) == "Windows.UI.Core.CoreWindow" {
            return; // le menu est peut-être ouvert : ne pas le faire sauter
        }
    }
    D.with(|s| {
        let Ok(l) = s.try_borrow() else { return };
        if let (true, Some(d)) = (l.iter().all(|d| d.mouse.is_none()), l.iter().find(|d| (d.mon.left, d.mon.top) == (0, 0))) {
            d.suivre_demarrer();
        }
    });
}

/// La souris change d'élément : l'aperçu suit (après une petite attente).
fn viser(hwnd: HWND, i: Option<usize>) {
    if with(|d| std::mem::replace(&mut d.vise, i) == i) != Some(false) {
        return;
    }
    // La souris arrive sur Démarrer : la place du menu est prête avant le clic.
    with(|d| {
        if i.and_then(|i| d.items.get(i)).is_some_and(|it| matches!(it.kind, Kind::Start)) {
            d.suivre_demarrer();
        }
    });
    unsafe {
        let _ = KillTimer(hwnd, APERCU);
        let a_montrer = i.is_some_and(|i| with(|d| d.items.get(i).is_some_and(|it| matches!(&it.kind, Kind::App { wins, .. } if !wins.is_empty()) || matches!(it.kind, Kind::Minimized(_)))) == Some(true));
        if a_montrer && config::get().dock_apercus {
            SetTimer(hwnd, APERCU, if apercu::ouvert() { 90 } else { 420 }, None);
        } else {
            apercu::fermer_bientot();
        }
    }
}

fn montrer_apercu() {
    let cible = with(|d| {
        let i = d.vise?;
        let wins = match &d.items.get(i)?.kind {
            Kind::App { wins, .. } => wins.clone(),
            Kind::Minimized(h) => vec![*h],
            _ => return None,
        };
        d.ancre(i).map(|a| (wins, a))
    })
    .flatten();
    if let Some((wins, (x, y))) = cible {
        apercu::montrer(&wins, x, y);
        with(|d| d.draw());
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGED {
        crate::verre::suivre(hwnd);
    }
    let _p = pour(hwnd);
    unsafe {
        static SHELLHOOK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        if msg == *SHELLHOOK.get_or_init(|| RegisterWindowMessageW(w!("SHELLHOOK"))) {
            // 0x8006 : une fenêtre clignote ; 4 et 0x8004 : une fenêtre passe devant.
            let h = HWND(lp.0 as *mut c_void);
            match wp.0 {
                0x8006 if h != GetForegroundWindow() => pastilles::clignote(h, true),
                4 | 0x8004 => pastilles::clignote(h, false),
                _ => {}
            }
            return LRESULT(0);
        }
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER => {
                if wp.0 == ANIM {
                    with(|d| d.tick());
                } else if wp.0 == PERF {
                    // Personne devant l'ordinateur depuis une minute : une image par seconde suffit.
                    let calme = extras::sans_activite() >= 60_000;
                    with(|d| {
                        if !calme || d.anime.is_none_or(|t| t.elapsed().as_millis() >= 1000) {
                            d.anime = Some(Instant::now());
                            d.animer_perf();
                        }
                    });
                } else if wp.0 == APERCU {
                    let _ = KillTimer(hwnd, APERCU);
                    montrer_apercu();
                } else if wp.0 == RESSORT {
                    let _ = KillTimer(hwnd, RESSORT);
                    if let Some((h, encore)) = with(detendre).flatten() {
                        if encore {
                            SetTimer(hwnd, RESSORT, 1500, None);
                        }
                        if IsWindow(h).as_bool() && GetForegroundWindow() != h {
                            activate(h);
                        }
                    }
                } else {
                    with(|d| {
                        let hide = crate::ilot::fullscreen_app(&d.mon);
                        if hide != d.hidden_fs {
                            d.hidden_fs = hide;
                            let _ = ShowWindow(d.hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
                        }
                        if !hide && !extras::menu_ouvert() {
                            let _ = SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                        }
                        // La vraie barre réapparaît parfois (touche Windows...) : on la recache.
                        trayhost::keep_on_top();
                        if replacing() {
                            for b in taskbars() {
                                if IsWindowVisible(b).as_bool() {
                                    let _ = ShowWindow(b, SW_HIDE);
                                }
                            }
                        }
                        d.refresh();
                        d.draw_si_change();
                    });
                    if config::get().dock_menu_suit && docks().first() == Some(&hwnd) {
                        suivre_demarrer_principal();
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                // Bouton enfoncé sur une appli : clic, ou début d'un glissement pour la déplacer.
                let (x, y) = pt(lp);
                if let Some(i) = with(|d| d.item_at(x, y).filter(|&i| d.items.get(i).is_some_and(|it| it.kind.rangee().is_some()))).flatten() {
                    with(|d| d.appui = Some((i, if d.cote.vertical() { y } else { x })));
                    SetCapture(hwnd);
                }
                LRESULT(0)
            }
            0x0215 /* WM_CAPTURECHANGED */ => {
                // Capture perdue (Alt+Tab...) : le glissement est annulé.
                with(|d| {
                    if d.glisse.take().is_some() || d.appui.take().is_some() {
                        d.refresh();
                        d.draw();
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt(lp);
                if with(|d| d.glisser(if d.cote.vertical() { y } else { x })).unwrap_or(false) {
                    return LRESULT(0);
                }
                let Some(place) = with(|d| d.place(x, y)).flatten() else {
                    return if with(|d| d.mouse.is_some()) == Some(true) { SendMessageW(hwnd, WM_MOUSELEAVE_, WPARAM(0), LPARAM(0)) } else { LRESULT(0) };
                };
                let i = with(|d| d.item_at(x, y)).flatten();
                viser(hwnd, i);
                with(|d| {
                    if d.mouse.is_none() {
                        let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    d.mouse = Some(place);
                    d.left_at = None;
                    d.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE_ => {
                if with(|d| d.menu) == Some(true) {
                    return LRESULT(0); // le menu vient de prendre la souris : on garde la loupe
                }
                viser(hwnd, None);
                with(|d| {
                    d.mouse = None;
                    d.left_at = Some(Instant::now());
                    d.start_anim();
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = pt(lp);
                // D'abord relâcher le glissement : ReleaseCapture envoie WM_CAPTURECHANGED, qui l'annulerait.
                let depose = with(|d| d.relacher()).flatten();
                let _ = ReleaseCapture();
                if let Some((ecran, gardees)) = depose {
                    // Une icône vient d'être déposée : l'ordre des applis gardées est enregistré.
                    changer_epingles(&ecran, |v| v.sort_by_key(|p| gardees.iter().position(|k| *k == p.to_lowercase()).unwrap_or(usize::MAX)));
                    recomposer();
                    return LRESULT(0);
                }
                if let Some(i) = with(|d| d.item_at(x, y)).flatten() {
                    click(hwnd, i);
                }
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                let (x, y) = pt(lp);
                let i = with(|d| d.item_at(x, y)).flatten();
                if let Some(Kind::App { path, .. }) = i.and_then(|i| with(|d| d.items.get(i).map(|it| it.kind.clone())).flatten()) {
                    stash::open(&path);
                } else if let Some(path) = i.and_then(|i| with(|d| d.dossier_de(i)).flatten()) {
                    stash::open(&path);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = pt(lp);
                let i = with(|d| d.item_at(x, y)).flatten();
                match i {
                    Some(i) => menu(hwnd, i),
                    None => {
                        let e = vec![(8, tr("Ajouter un dossier…", "Add a folder…").to_string(), false), (0, String::new(), false), (9, tr("Réglages du dock…", "Dock settings…").to_string(), false)];
                        match show_checked(hwnd, &e) {
                            8 => {
                                let ecran = with(|d| d.ecran.clone()).unwrap_or_default();
                                choisir_dossier(hwnd, &ecran);
                            }
                            9 => reglages::open_tab(reglages::onglet::DOCK),
                            _ => {}
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // Molette sur le haut-parleur : le volume.
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                let on_vol = with(|d| d.item_at(p.x as f32, p.y as f32).and_then(|i| d.items.get(i)).is_some_and(|it| matches!(it.kind, Kind::TrayVol))).unwrap_or(false);
                if on_vol {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                    let (v, _) = media::volume().unwrap_or((0.5, false));
                    media::set_volume(v + delta * 0.02);
                    with(|d| {
                        d.refresh();
                        d.draw();
                    });
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut c_void);
                let paths = crate::glisser::liste(hdrop);
                let mut p = POINT::default();
                let _ = DragQueryPoint(hdrop, &mut p);
                DragFinish(hdrop);
                let appli = with(|d| d.appli_visee(p.x as f32, p.y as f32)).flatten();
                if let Some(m) = appli.and_then(|a| ouvrir_avec::moyen(&a.1, &a.2, &paths, lnk_target)) {
                    ouvrir_avec::ouvrir(m, paths);
                    return LRESULT(0);
                }
                let dossier = with(|d| d.dossier_vise(p.x as f32, p.y as f32).and_then(|i| d.dossier_de(i))).flatten();
                match dossier {
                    Some(dossier) => stash::deposer(hwnd, &paths, &dossier),
                    None => garder(&with(|d| d.ecran.clone()).unwrap_or_default(), &paths),
                }
                recomposer();
                LRESULT(0)
            }
            WM_TRAY_CHANGED => {
                panneau::actualiser();
                crate::ilot::icones_changees();
                LRESULT(0)
            }
            WM_APPBAR => {
                // Une appli passe en plein écran : le dock s'efface.
                if wp.0 as u32 == ABN_FULLSCREENAPP {
                    with(|d| {
                        // (Seulement si c'est bien sur l'écran de ce dock.)
                        let full = lp.0 != 0 && crate::ilot::fullscreen_app(&d.mon);
                        d.hidden_fs = full;
                        let _ = ShowWindow(d.hwnd, if full { SW_HIDE } else { SW_SHOWNOACTIVATE });
                    });
                } else if wp.0 as u32 == ABN_POSCHANGED {
                    with(|d| {
                        d.update_appbar();
                        d.relayout();
                    });
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
                with(|d| {
                    d.update_appbar();
                    d.relayout();
                    d.start_anim();
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Le dock avec des applis fictives (nom, icône, gardée, ouverte), dessiné hors écran
    /// (image du README).
    pub(crate) fn vitrine(applis: Vec<(String, Image, bool, bool)>, mesures: &crate::sysinfo::Perf) -> Canvas {
        let mut d = Dock::nouveau(HWND::default(), &ecrans::tous()[0].cle);
        d.relayout();
        d.items = vec![Item::new(Kind::Start, "Start", None)];
        for (i, (nom, icone, pinned, ouverte)) in applis.into_iter().enumerate() {
            // Une fausse fenêtre suffit pour le point sous l'icône.
            let wins = if ouverte { vec![HWND((0x7000_0000 + i) as *mut c_void)] } else { Vec::new() };
            d.items.push(Item::new(Kind::App { key: nom.clone(), path: PathBuf::new(), pinned, wins, ailleurs: Vec::new() }, nom, Some(Arc::new(icone))));
        }
        let n = d.items.iter().position(|i| matches!(i.kind, Kind::App { pinned: false, .. })).unwrap_or(d.items.len());
        d.items.insert(n, Item::new(Kind::Downloads, "Downloads", None));
        d.items.insert(n + 1, Item::new(Kind::Trash, "Recycle Bin", None));
        perf::avancer(mesures);
        d.tuiles = perf::tuiles(&config::get().perf_mesures, mesures);
        d.items.extend(d.tuiles.iter().enumerate().map(|(i, t)| Item::new(Kind::Perf(i, t.largeur()), t.bulle(), None)));
        for k in [Kind::TrayChevron, Kind::TrayNet, Kind::TrayVol, Kind::TrayLangue(tr("FRA", "ENG").into()), Kind::ShowDesktop] {
            d.items.push(Item::new(k, "", None));
        }
        d.draw();
        d.canvas
    }

    /// Applis web ouvertes et raccourci qui serait gardé dans le dock :
    /// `cargo test --release applis_web_reelles -- --ignored --nocapture`
    #[test]
    fn appli_du_store() {
        let p = epingle_store("Editeur.Appli_8wekyb3d8bbwe!App");
        assert_eq!(identite(&p), "uwp:Editeur.Appli_8wekyb3d8bbwe!App");
        assert!(!est_dossier(&p) && appli_store("C:\\x.exe").is_none() && appli_store("é").is_none());
        // Elle ouvre ses fenêtres elle-même : reconnue par sa famille.
        let ouverte = appid::identity("C:\\Program Files\\WindowsApps\\Editeur.Appli_1.2.0.0_x64__8wekyb3d8bbwe\\appli.exe");
        assert!(meme_paquet(&identite(&p), &ouverte));
        assert!(!meme_paquet(&identite(&p), "pkg:editeur.autre_8wekyb3d8bbwe\\appli.exe") && !meme_paquet("c:\\x.exe", &ouverte));
    }

    /// Une appli du Store gardée a son nom, son icône, et une seule place (dossier d'essai) :
    /// `cargo test --release store_garde_reel -- --ignored`
    #[test]
    #[ignore]
    fn store_garde_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
        let id = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        if !stash::appli_existe(id) {
            return println!("Calculatrice absente : rien à essayer");
        }
        let p = epingle_store(id);
        config::update(|c| (c.dock, c.dock_par_ecran, c.dock_apps) = (true, false, vec![p.clone()]));
        let mut d = Dock::nouveau(HWND::default(), "");
        d.refresh();
        let gardees: Vec<&Item> = d.items.iter().filter(|i| matches!(i.kind, Kind::App { pinned: true, .. })).collect();
        assert!(gardees.len() == 1 && gardees[0].icon.is_some() && !gardees[0].name.is_empty() && !gardees[0].name.contains('!'), "{}", gardees[0].name);
        assert_eq!(config::get().dock_apps, [p]);
        config::update(|c| c.dock_apps.clear());
    }

    #[test]
    #[ignore]
    fn applis_web_reelles() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        for h in app_windows() {
            if let Some(id) = appmenu::app_id(h).filter(|i| i.contains("_crx_")) {
                let lien = raccourci_appli_web(&id);
                println!("{} | {id} | {lien:?}", win_title(h));
                assert_eq!(lien.and_then(|l| lnk_app_id(&l)), Some(id));
            }
        }
    }

    thread_local! {
        static TOUCHES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    unsafe extern "system" fn proc_essai(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if matches!(m, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_SYSCOMMAND) {
            TOUCHES.with(|t| t.set(t.get() + 1));
        }
        DefWindowProcW(h, m, wp, lp)
    }

    /// Amène une petite fenêtre devant, puis rend la place à celle d'avant, sans qu'aucune
    /// touche n'arrive : `cargo test --release premier_plan_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn premier_plan_reel() {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_essai), hInstance: hinst, lpszClassName: w!("EssaiPremierPlan"), ..Default::default() });
            let avant = GetForegroundWindow();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, w!("EssaiPremierPlan"), w!("essai"), WS_POPUP | WS_VISIBLE, 40, 40, 120, 60, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let attendre = || {
                let t = Instant::now();
                while t.elapsed().as_millis() < 300 {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            };
            let mut reussis = 0;
            for _ in 0..3 {
                activate(h);
                attendre();
                let devant = GetForegroundWindow() == h;
                activate(avant);
                attendre();
                reussis += (devant && GetForegroundWindow() == avant) as u32;
            }
            let _ = DestroyWindow(h);
            println!("aller-retour réussis : {reussis}/3, touches reçues : {}", TOUCHES.with(|t| t.get()));
            assert_eq!((reussis, TOUCHES.with(|t| t.get())), (3, 0));
        }
    }

    /// Dock avec les performances, et coût d'une image :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_dock_perf -- --ignored --nocapture`
    /// (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    #[ignore]
    fn rendu_dock_perf() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        config::update(|c| (c.dock, c.dock_barre, c.dock_zone, c.dock_perf) = (true, true, true, true));
        crate::sysinfo::start_perf();
        std::thread::sleep(std::time::Duration::from_millis(3300));
        let mut d = Dock::nouveau(HWND::default(), &ecrans::tous()[0].cle);
        d.relayout();
        d.refresh();
        d.draw();
        crate::render::enregistrer(&d.canvas, "dockperf");
        let mesurer = |n: u32, f: &mut dyn FnMut()| {
            let t = Instant::now();
            (0..n).for_each(|_| f());
            t.elapsed().as_secs_f64() * 1000.0 / n as f64
        };
        let tuiles = mesurer(200, &mut || d.animer_perf());
        let complet = mesurer(50, &mut || d.draw());
        println!("image : {tuiles:.2} ms (dock entier : {complet:.2} ms)");
        assert_eq!(d.fonds.len(), d.tuiles.len());
    }

    /// Le dock dans chaque couleur : `rendu_couleurs -- --ignored`, comme ci-dessous.
    #[test]
    #[ignore]
    fn rendu_couleurs() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        use config::Couleur::*;
        for (n, (c, o)) in [(Noir, 62), (Graphite, 64), (Clair, 80), (Accent, 90), (Bleu, 80)].into_iter().enumerate() {
            config::update(|k| (k.dock_couleur, k.dock_opacite, k.dock_perf) = (c, o, true));
            let mesures = crate::perf::tests::exemple();
            let applis = [("A", true), ("B", true), ("C", false)].map(|(n, o)| (n.to_string(), Image { w: 1, h: 1, px: vec![0xFF40_90E0] }, o, o));
            crate::render::enregistrer(&vitrine(applis.into(), &mesures), &format!("couleur{n}"));
        }
    }

    /// Ce que coûte une image de l'animation des performances, en entier et en partie (fenêtre
    /// hors de l'écran) : `cargo test --release cout_animation -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cout_animation() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|k| (k.dock, k.dock_perf) = (true, true));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            crate::sysinfo::start_perf();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let mut d = Dock::nouveau(HWND::default(), &ecrans::tous()[0].cle);
            d.relayout();
            d.refresh();
            let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            d.hwnd = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP, -30000, -30000, 10, 10, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            d.win.0 = -30000;
            let _ = ShowWindow(d.hwnd, SW_SHOWNOACTIVATE);
            d.draw();
            assert!(!d.fonds.is_empty());
            let zone = RECT { left: d.fonds[0].0, top: d.fonds[0].1, right: d.fonds[0].0 + d.fonds[0].2, bottom: d.canvas.h };
            assert!(zone.right > zone.left);
            let chrono = |f: &mut dyn FnMut()| {
                let t = std::time::Instant::now();
                (0..300).for_each(|_| f());
                t.elapsed().as_secs_f64() * 1000.0 / 300.0
            };
            println!("tout redessiner : {:.2} ms", chrono(&mut || d.draw()));
            println!("tuiles, tout envoyer : {:.2} ms", chrono(&mut || { d.animer_perf(); d.present() }));
            println!("tuiles, zone seule : {:.2} ms", chrono(&mut || d.animer_perf()));
            println!("envoi seul, entier : {:.2} ms ; zone : {:.2} ms", chrono(&mut || d.present()), chrono(&mut || d.presenter_zone(zone)));
            let _ = DestroyWindow(d.hwnd);
        }
    }

    /// Le vrai dock (sans appli à toi) avec chaque effet, devant des rayures ; visible 2 s :
    /// `FERRISDESK_RENDU=dossier cargo test dock_verre_reel -- --ignored`
    #[test]
    #[ignore]
    fn dock_verre_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let (x0, y0, w, h) = (700, 350, 520, 160);
            let fond = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x0, y0, w, h, HWND::default(), HMENU::default(), None, None).unwrap();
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
            pomper(50);
            let dc = GetDC(fond);
            for i in 0..w / 20 {
                let b = CreateSolidBrush(COLORREF([0x0030_90F0, 0x00C0_5020, 0x0040_B060, 0x00F0_F0F0][i as usize % 4]));
                FillRect(dc, &RECT { left: i * 20, top: 0, right: i * 20 + 20, bottom: h }, b);
                let _ = DeleteObject(b);
            }
            ReleaseDC(fond, dc);
            for (nom, effet, o, t) in [("dock_depoli", Effet::VerreDepoli, 30, 0), ("dock_clair", Effet::VerreTransparent, 30, 0), ("dock_mica", Effet::Flou, 30, 0), ("dock_plein", Effet::Teinte, 62, 0), ("dock_depoli_60", Effet::VerreDepoli, 30, 60)] {
                config::update(|k| (k.dock_effet, k.dock_opacite, k.dock_transparence) = (effet, o, t));
                let mut d = Dock::nouveau(HWND::default(), &ecrans::tous()[0].cle);
                d.canvas = Canvas::new(w, 110);
                d.surface = Surface::new(w, 110);
                d.items = [Kind::Start, Kind::Downloads, Kind::Trash].map(|k| Item::new(k, "", None)).into();
                d.win = (x0, y0 + h - d.canvas.h, w, d.canvas.h);
                d.hwnd = CreateWindowExW(ex | WS_EX_LAYERED, w!("STATIC"), w!(""), WS_POPUP, x0, y0, 10, 10, HWND::default(), HMENU::default(), None, None).unwrap();
                d.draw();
                let _ = ShowWindow(d.hwnd, SW_SHOWNOACTIVATE);
                crate::verre::suivre(d.hwnd);
                pomper(300);
                let ecran = GetDC(HWND::default());
                let s = Surface::new(w, h);
                BitBlt(s.dc, 0, 0, w, h, ecran, x0, y0, SRCCOPY).unwrap();
                ReleaseDC(HWND::default(), ecran);
                let mut c = Canvas::new(w, h);
                std::ptr::copy_nonoverlapping(s.bits, c.px.as_mut_ptr(), (w * h) as usize);
                c.px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
                crate::render::enregistrer_calque(&c, nom);
                crate::verre::retirer(d.hwnd);
                let _ = DestroyWindow(d.hwnd);
            }
            let _ = DestroyWindow(fond);
        }
    }

    /// Le vrai dossier Téléchargements de Windows, tel quel puis dans plusieurs couleurs.
    #[test]
    #[ignore]
    fn rendu_telechargements() {
        let icone = stash::load_item(stash::telechargements_dir().unwrap()).icon.unwrap();
        let couleurs = [reglages::accent(), [0, 120, 215], [232, 17, 35], [16, 124, 16], [255, 185, 0], [136, 23, 152], [40, 40, 44]];
        let (t, n) = (96, couleurs.len() as i32 + 1);
        for (nom, fond) in [("sombre", [28, 28, 34]), ("clair", [240, 240, 244])] {
            let mut c = Canvas::new(n * (t + 16), t + 16);
            c.fill_round_rect(0.0, 0.0, c.w as f32, c.h as f32, 0.0, fond, 1.0);
            for i in 0..n {
                let x = i * (t + 16) + 8;
                match couleurs.get((i - 1) as usize) {
                    Some(k) => c.draw_image(&icone.teinte(*k), x, 8, t, 1.0, &|_, _| true),
                    None => c.draw_image(&icone, x, 8, t, 1.0, &|_, _| true),
                }
            }
            crate::render::enregistrer(&c, &format!("telechargements_{nom}"));
        }
    }

    /// Ce que coûte la mise à jour du dock, faite chaque seconde, avec 15 raccourcis gardés :
    /// `cargo test --release cout_seconde -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cout_seconde() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        fn raccourcis(dir: &std::path::Path, out: &mut Vec<String>) {
            for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.is_dir() {
                    raccourcis(&p, out);
                } else if p.extension().is_some_and(|e| e == "lnk") {
                    out.push(p.display().to_string());
                }
            }
        }
        let mut pins = Vec::new();
        raccourcis(&PathBuf::from(std::env::var("PROGRAMDATA").unwrap()).join("Microsoft\\Windows\\Start Menu\\Programs"), &mut pins);
        pins.truncate(15);
        config::update(|k| (k.dock, k.dock_perf, k.dock_apps) = (true, false, pins.clone()));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        let mut d = Dock::nouveau(HWND::default(), &ecrans::tous()[0].cle);
        d.relayout();
        d.refresh();
        let chrono = |f: &mut dyn FnMut()| {
            let t = std::time::Instant::now();
            (0..40).for_each(|_| f());
            t.elapsed().as_secs_f64() * 1000.0 / 40.0
        };
        println!("raccourcis : {} ; fenêtres : {}", pins.len(), app_windows().len());
        println!("refresh : {:.2} ms", chrono(&mut || d.refresh()));
        println!("dont raccourcis : {:.2} ms", chrono(&mut || pins.iter().for_each(|p| { std::hint::black_box((lnk_target(std::path::Path::new(p)), lnk_app_id(std::path::Path::new(p)))); })));
        println!("dont fenêtres : {:.2} ms", chrono(&mut || app_windows().into_iter().for_each(|h| { std::hint::black_box((exe_of(h), appmenu::app_id(h))); })));
        println!("dont corbeille : {:.2} ms", chrono(&mut || { std::hint::black_box((pastilles::corbeille_pleine(), stash::telechargements_dir(), media::volume())); }));
        println!("îlot, plein écran et maximisée : {:.2} ms", chrono(&mut || { std::hint::black_box((crate::ilot::fullscreen_app(&d.mon), fenetre_maximisee(d.hmon), taskbars())); }));
        println!("enclos, relecture du bureau (toutes les 2 s) : {:.2} ms", chrono(&mut || crate::enclos::poll()));
    }

    /// Les quatre côtés : chaque icône est là où on clique, l'aperçu s'ouvre vers le bureau, et
    /// l'étiquette d'un dock vertical ne retient pas la souris.
    #[test]
    fn quatre_cotes() {
        let c = Canvas::new(1000, 600);
        assert_eq!(cadre(DockCote::Bas, &c, 10.0, 50.0, 8.0, 40.0), (10.0, 552.0, 50.0, 40.0));
        assert_eq!(cadre(DockCote::Haut, &c, 10.0, 50.0, 8.0, 40.0), (10.0, 8.0, 50.0, 40.0));
        assert_eq!(cadre(DockCote::Gauche, &c, 10.0, 50.0, 8.0, 40.0), (8.0, 10.0, 40.0, 50.0));
        assert_eq!(cadre(DockCote::Droite, &c, 10.0, 50.0, 8.0, 40.0), (952.0, 10.0, 40.0, 50.0));
        for cote in DockCote::TOUS {
            let mut d = Dock::nouveau(HWND::default(), "");
            (d.cote, d.canvas) = (cote, if cote.vertical() { Canvas::new(460, 900) } else { Canvas::new(900, 140) });
            d.surface = unsafe { Surface::new(d.canvas.w, d.canvas.h) };
            d.items = ["A", "B", "C"].map(|n| Item::new(Kind::App { key: n.into(), path: PathBuf::new(), pinned: true, wins: vec![], ailleurs: vec![] }, n, None)).into();
            d.items.push(Item::new(Kind::Trash, "Corbeille", None));
            d.draw();
            for i in 0..4 {
                let r = d.rects[i];
                let (x, y) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                assert_eq!(d.item_at(x, y), Some(i), "{cote:?}");
                // Jusqu'au bord de l'écran.
                let a = d.place(x, y).unwrap();
                let (bx, by) = d.point(a, d.profondeur(r) - r.3 - 13.0);
                assert_eq!(d.item_at(bx, by), Some(i), "{cote:?}");
                // Le point d'ancrage est après l'icône, du côté du bureau.
                let (ax, ay) = d.ancre(i).unwrap();
                let (px, py) = ((ax - d.win.0) as f32, (ay - d.win.1) as f32);
                assert!(d.profondeur((px, py, 0.0, 0.0)) >= d.profondeur(r) - 1.0 && d.sur(r, if cote.vertical() { py } else { px }, 0.0), "{cote:?}");
                // Loin sur le bureau.
                let (lx, ly) = d.point(a, d.bar_height() + 60.0);
                assert_eq!(d.item_at(lx, ly), None);
                assert_eq!(d.place(lx, ly).is_none(), cote.vertical());
            }
            // La première icône glissée après la troisième.
            let (debut, l) = d.etendue(d.rects[0]);
            d.appui = Some((0, debut + l / 2.0));
            let fin = d.etendue(d.rects[2]).0 + l / 2.0;
            assert!(d.glisser(fin));
            assert_eq!(d.relacher().unwrap().1, ["B", "C", "A"], "{cote:?}");
        }
        // Une fenêtre ouverte depuis le dock reste sur son écran.
        let ec = RECT { left: 1920, top: 0, right: 3840, bottom: 1080 };
        assert_eq!(ecrans::pres_du_dock(DockCote::Bas, (2000, 1000), 400, 300, &ec, 10), (1928, 690));
        assert_eq!(ecrans::pres_du_dock(DockCote::Haut, (2900, 80), 400, 300, &ec, 10), (2700, 90));
        assert_eq!(ecrans::pres_du_dock(DockCote::Gauche, (2000, 1060), 400, 300, &ec, 10), (2010, 772));
        assert_eq!(ecrans::pres_du_dock(DockCote::Droite, (3760, 500), 400, 300, &ec, 10), (3350, 350));
    }

    /// Le dock complet (mesures, zone de notification, heure) sur chaque côté, au repos et
    /// sous la souris : `FERRISDESK_RENDU=dossier cargo test --release rendu_cotes -- --ignored`
    #[test]
    #[ignore]
    fn rendu_cotes() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
        config::update(|c| (c.dock, c.dock_barre, c.dock_zone, c.dock_perf, c.dock_heure) = (true, true, true, true, true));
        crate::sysinfo::start_perf();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        for cote in DockCote::TOUS {
            config::update(|c| c.dock_cote = cote);
            let e = ecrans::tous()[0].clone();
            let mut d = Dock::nouveau(HWND::default(), &e.cle);
            d.relayout();
            d.refresh();
            let n = d.items.iter().position(|i| matches!(i.kind, Kind::Downloads)).unwrap();
            for k in 0..4 {
                let it = Item::new(Kind::App { key: k.to_string(), path: PathBuf::new(), pinned: true, wins: if k == 1 { vec![HWND(0x7000_0000 as *mut c_void)] } else { vec![] }, ailleurs: vec![] }, format!("Appli {k}"), None);
                d.items.insert(n, it);
            }
            // Contre le bon bord de l'écran, sur toute sa longueur.
            let (m, w) = (e.rect, d.win);
            let colle = match cote {
                DockCote::Bas => w.1 + w.3 == m.bottom,
                DockCote::Haut => w.1 == m.top,
                DockCote::Gauche => w.0 == m.left,
                DockCote::Droite => w.0 + w.2 == m.right,
            };
            assert!(colle && (if cote.vertical() { w.3 == m.bottom - m.top } else { w.2 == m.right - m.left }), "{cote:?} {w:?}");
            d.draw();
            assert_eq!(d.fonds.len(), d.tuiles.len(), "{cote:?}");
            let avant = d.canvas.px.len();
            let t = Instant::now();
            for _ in 0..30 {
                d.draw();
            }
            println!("{cote:?} : {:.2} ms par image, {} Ko", t.elapsed().as_secs_f64() * 1000.0 / 30.0, avant * 4 / 1024);
            crate::render::enregistrer(&d.canvas, &format!("cote{cote:?}"));
            let (debut, l) = d.etendue(d.rects[n + 1]);
            (d.mouse, d.hover_t) = (Some(debut + l / 2.0), 1.0);
            d.draw();
            // Même plein, et sous la loupe, le dock tient sur l'écran.
            for (r, i) in d.rects.iter().zip(&d.items) {
                let (debut, l) = d.etendue(*r);
                assert!(debut >= 0.0 && debut + l <= d.long(), "{cote:?} {} {debut} {l}", i.name);
            }
            crate::render::enregistrer(&d.canvas, &format!("cote{cote:?}survol"));
            (d.mouse, d.hover_t, d.hide_t) = (None, 0.0, 0.5);
            d.draw();
        }
    }

    /// De vrais docks et de vrais îlots sur un bureau invisible, sur chaque côté de chaque
    /// écran : `cargo test --release cotes_reels -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cotes_reels() {
        use pile::tests::Essai;
        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        std::thread::spawn(|| unsafe {
            let bureau = CreateDesktopW(w!("FerrisdeskEssaiCotes"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            assert!(bureau != 0 && SetThreadDesktop(bureau) != 0);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let e = Essai::neuf("cotes", &["Projets"], &["a.txt"]);
            config::update(|c| {
                *c = config::Config { dock_barre: false, dock_zone: false, dock_auto: false, dock_apps: vec![epingle(&e.0.join("Projets"))], ..Default::default() };
            });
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
            let rect = |h: HWND| {
                let mut r = RECT::default();
                GetWindowRect(h, &mut r).unwrap();
                r
            };
            // Les fenêtres de cette classe, sur ce bureau.
            let toutes = |classe: PCWSTR| {
                let (mut l, mut h) = (Vec::new(), HWND::default());
                while let Ok(n) = FindWindowExW(HWND::default(), h, classe, PCWSTR::null()) {
                    l.push(n);
                    h = n;
                }
                l
            };
            let ecrans = ecrans::tous();
            for ec in &ecrans {
                crate::ilot::create(&ec.cle);
            }
            let ilot = |ec: &ecrans::Ecran| toutes(w!("FerrisdeskIlot")).into_iter().map(rect).find(|r| r.left >= ec.rect.left && r.right <= ec.rect.right).unwrap();
            for cote in DockCote::TOUS {
                for place in [config::IlotPosition::Centre, config::IlotPosition::Gauche, config::IlotPosition::Droite] {
                    config::update(|c| (c.dock_cote, c.ilot_position, c.dock_auto) = (cote, place, false));
                    config_changed();
                    assert!(!panneau::ouvert(), "le panneau de l'ancien côté devrait être fermé");
                    ecrans.iter().for_each(|e| crate::ilot::suivre_dock(&e.cle));
                    pomper(150);
                    for ec in &ecrans {
                        let h = docks().into_iter().find(|h| { let _p = pour(*h); with(|d| d.ecran == ec.cle) == Some(true) }).unwrap();
                        let _p = pour(h);
                        let (z, d, i) = (ec.travail, rect(h), ilot(ec));
                        let colle = match cote {
                            DockCote::Bas => d.bottom == z.bottom,
                            DockCote::Haut => d.top == z.top,
                            DockCote::Gauche => d.left == z.left,
                            DockCote::Droite => d.right == z.right,
                        };
                        assert!(colle, "{cote:?} {d:?} {z:?}");
                        // L'îlot n'est ni sous le dock, ni déplacé sans raison.
                        let ep = with(|d| (d.taille() * 1.32 + 8.0 * d.s) as i32).unwrap();
                        assert_eq!(i.top >= ec.rect.top + ep, cote == DockCote::Haut, "{cote:?} {i:?}");
                        assert!(cote != DockCote::Gauche || i.left >= ec.rect.left + ep, "{i:?}");
                        assert!(cote != DockCote::Droite || i.right <= ec.rect.right - ep, "{i:?}");
                    }
                }
                // Un clic sur le dossier : son contenu s'ouvre du côté du bureau, sur le bon écran.
                for ec in &ecrans {
                    let h = docks().into_iter().find(|h| { let _p = pour(*h); with(|d| d.ecran == ec.cle) == Some(true) }).unwrap();
                    let _p = pour(h);
                    let (r, ep) = with(|d| (d.rects[d.items.iter().position(|i| i.name == "Projets").unwrap()], (d.taille() * 1.32 + 8.0 * d.s) as i32)).unwrap();
                    let l = LPARAM(((r.1 + r.3 / 2.0) as isize) << 16 | (r.0 + r.2 / 2.0) as isize);
                    let _ = PostMessageW(h, WM_LBUTTONDOWN, WPARAM(1), l);
                    let _ = PostMessageW(h, WM_LBUTTONUP, WPARAM(0), l);
                    pomper(200);
                    let p = rect(toutes(w!("FerrisdeskPanneau"))[0]);
                    let z = ec.travail;
                    assert!(p.left >= ec.rect.left && p.right <= ec.rect.right && p.top >= ec.rect.top && p.bottom <= ec.rect.bottom, "{cote:?} {p:?}");
                    let libre = match cote {
                        DockCote::Bas => p.bottom <= z.bottom - ep,
                        DockCote::Haut => p.top >= z.top + ep,
                        DockCote::Gauche => p.left >= z.left + ep,
                        DockCote::Droite => p.right <= z.right - ep,
                    };
                    assert!(libre, "{cote:?} : le panneau couvre le dock ({p:?})");
                    println!("{cote:?} sur {} : dock {:?}, panneau {:?}", ec.rect.left, rect(h), p);
                }
            }
            // Masqué tout seul en haut : l'îlot remonte, et redescend quand le dock se montre.
            config::update(|c| (c.dock_cote, c.ilot_position, c.dock_auto, c.dock_auto_max) = (DockCote::Haut, config::IlotPosition::Centre, true, false));
            config_changed();
            pomper(1300);
            let ec = &ecrans[0];
            assert_eq!(ilot(ec).top, ec.rect.top);
            let _p = pour(docks()[0]);
            with(|d| {
                d.mouse = Some(d.long() / 2.0);
                d.start_anim();
            });
            pomper(500);
            assert!(ilot(ec).top > ec.rect.top + 40, "{:?}", ilot(ec));
            for h in docks() {
                destroy(h);
            }
            assert_eq!(ilot(ec).top, ec.rect.top, "plus de dock : l'îlot reprend sa place");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn dossiers_gardes() {
        assert!(est_dossier("C:\\Projets\\") && est_dossier("D:\\") && !est_dossier("C:\\Appli.lnk"));
        assert_eq!(chemin_dossier("C:\\Projets\\"), Path::new("C:\\Projets"));
        assert_eq!(chemin_dossier("D:\\").to_string_lossy(), "D:\\");
        // Le nom dans les réglages est le même dans les deux sens.
        for p in ["C:\\Windows\\", "C:\\"] {
            let k = Kind::Dossier { key: p.to_lowercase(), path: chemin_dossier(p), commun: true };
            assert_eq!(cle_dossier(&k), p);
            assert_eq!(epingle(&chemin_dossier(p)), p);
        }
        assert_eq!(epingle(Path::new("C:\\Windows\\explorer.exe")), "C:\\Windows\\explorer.exe");
        assert_eq!(stash::nom_dossier(Path::new("\\\\serveur\\commun")), "commun");
        assert!(stash::sur_le_reseau(Path::new("\\\\serveur\\commun")) && !stash::sur_le_reseau(Path::new("C:\\Windows")));
    }

    /// Des dossiers gardés dans le dock : ancien réglage reconnu, rangées, dépôt de fichiers.
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_dossiers_dock -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rendu_dossiers_dock() {
        use pile::tests::Essai;
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        let e = Essai::neuf("dock", &["Projets", "Factures"], &["a.txt"]);
        let (projets, factures) = (e.0.join("Projets"), e.0.join("Factures"));
        let images = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join("Pictures");
        config::update(|c| (c.dock, c.dock_apps, c.dock_par_ecran) = (true, vec!["C:\\Windows\\explorer.exe".into(), projets.display().to_string(), images.display().to_string()], false));
        reconnaitre_dossiers();
        assert_eq!(config::get().dock_apps[1..], [format!("{}\\", projets.display()), format!("{}\\", images.display())]);
        let ecran = ecrans::tous()[0].cle.clone();
        garder(&ecran, &[factures.clone(), projets.clone()]);
        assert_eq!(config::get().dock_apps.len(), 4, "un dossier déjà là n'est pas ajouté deux fois");
        let mut d = Dock::nouveau(HWND::default(), &ecran);
        d.relayout();
        d.refresh();
        d.draw();
        let i = d.items.iter().position(|x| x.name == "Projets").unwrap();
        let noms = |d: &Dock| d.items.iter().skip(i).take(5).map(|x| x.name.clone()).collect::<Vec<_>>();
        println!("{:?}", noms(&d));
        assert_eq!(noms(&d)[2], "Factures");
        assert!(matches!(d.items[i + 3].kind, Kind::Downloads));
        // Au milieu de l'icône : ranger ; sur le bord : poser à côté.
        let r = d.rects[i];
        assert_eq!(d.dossier_vise(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), Some(i));
        assert_eq!(d.dossier_vise(r.0 + 1.0, r.1 + r.3 / 2.0), None);
        assert_eq!(d.dossier_de(i), Some(projets.clone()));
        (d.mouse, d.hover_t, d.depot) = (Some(r.0 + r.2 / 2.0), 1.0, Depot::Dossier(i));
        d.draw();
        crate::render::enregistrer(&d.canvas, "docksurvol");
        // La première appli gardée : ouvrir avec.
        let r = d.rects[1];
        assert_eq!(d.appli_visee(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0).map(|a| a.0), Some(1));
        assert!(d.appli_visee(r.0 + 1.0, r.1 + r.3 / 2.0).is_none() && d.dossier_vise(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0).is_none());
        (d.mouse, d.depot) = (Some(r.0 + r.2 / 2.0), Depot::Ouvrir(1));
        d.draw();
        crate::render::enregistrer(&d.canvas, "dockouvrir");
        (d.mouse, d.hover_t, d.depot) = (None, 0.0, Depot::Non);
        d.draw();
        crate::render::enregistrer(&d.canvas, "dockdossiers");
        // Déplacer « Projets » vers la droite : il passe après les autres dossiers, pas plus loin.
        d.appui = Some((i, r.0 + 5.0));
        assert!(d.glisser(r.0 + 900.0));
        let (_, gardees) = d.relacher().unwrap();
        assert_eq!(noms(&d)[2], "Projets");
        changer_epingles(&ecran, |v| v.sort_by_key(|p| gardees.iter().position(|k| *k == p.to_lowercase()).unwrap_or(usize::MAX)));
        assert!(config::get().dock_apps[3].ends_with("Projets\\"));
        // Un fichier rangé dans un dossier est déplacé ; déjà dedans, il ne bouge pas.
        stash::deposer(HWND::default(), &[e.0.join("a.txt")], &projets);
        assert!(projets.join("a.txt").exists() && !e.0.join("a.txt").exists());
        stash::deposer(HWND::default(), &[projets.join("a.txt"), projets.clone()], &projets);
        assert!(projets.join("a.txt").exists());
        config::update(|c| c.dock_apps.clear());
    }

    /// Un vrai dock sur un bureau invisible, et un fichier glissé dessus comme le fait
    /// l'Explorateur : rangé dans le dossier visé, ou gardé dans le dock.
    /// `cargo test --release depot_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn depot_reel() {
        use pile::tests::Essai;
        use windows::Win32::System::Ole::{IDropTarget, DROPEFFECT_NONE};
        use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        std::thread::spawn(|| unsafe {
            let bureau = CreateDesktopW(w!("FerrisdeskEssaiDepot"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            assert!(bureau != 0 && SetThreadDesktop(bureau) != 0);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let e = Essai::neuf("depot", &["Projets"], &["a.txt", "b.txt"]);
            let projets = e.0.join("Projets");
            config::update(|c| (c.dock, c.dock_barre, c.dock_auto, c.dock_par_ecran, c.dock_apps) = (true, false, true, false, vec![epingle(&projets)]));
            create(&ecrans::tous()[0].cle);
            let h = docks()[0];
            let _p = pour(h);
            with(|d| d.start_anim()); // comme le fait `config_changed`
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
            pomper(1500);
            assert!(with(|d| d.hide_t).unwrap() > 0.9, "le dock devrait être caché");
            let t: IDropTarget = crate::glisser::cible(h, DROPEFFECT_LINK, Some(survol_depot));
            let tous = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
            let cles = MODIFIERKEYS_FLAGS(1);
            // Vers le milieu de l'icône n° i, là où elle est à ce moment.
            let vers = |i: usize| with(|d| POINTL { x: d.win.0 + (d.rects[i].0 + d.rects[i].2 / 2.0) as i32, y: d.win.1 + d.win.3 - 20 }).unwrap();
            let glisser = |fichier: &str, i: usize| {
                let data = stash::donnees(&[e.0.join(fichier)]).unwrap();
                // Par le bas de l'écran : le dock se montre.
                let bas = with(|d| POINTL { x: d.win.0 + d.win.2 / 2, y: d.win.1 + d.win.3 - 2 }).unwrap();
                let mut ef = tous;
                t.DragEnter(&data, cles, bas, &mut ef).unwrap();
                pomper(600);
                assert!(with(|d| d.hide_t).unwrap() < 0.1, "le dock devrait être revenu");
                for _ in 0..30 {
                    ef = tous;
                    t.DragOver(cles, vers(i), &mut ef).unwrap();
                    pomper(15);
                }
                let (annonce, p) = (ef, vers(i));
                ef = tous;
                t.Drop(&data, cles, p, &mut ef).unwrap();
                assert_eq!(ef, DROPEFFECT_NONE, "la source ne doit rien effacer elle-même");
                pomper(700);
                assert!(with(|d| d.depot == Depot::Non && d.mouse.is_none()).unwrap());
                annonce
            };
            assert_eq!(glisser("a.txt", 1), DROPEFFECT_MOVE);
            assert!(projets.join("a.txt").exists() && !e.0.join("a.txt").exists());
            assert_eq!(config::get().dock_apps.len(), 1);
            // Sur Démarrer (pas un dossier) : gardé dans le dock, et le fichier ne bouge pas.
            assert_eq!(glisser("b.txt", 0), DROPEFFECT_LINK);
            assert!(e.0.join("b.txt").exists());
            // (Windows peut rendre la forme longue d'un chemin donné en forme courte.)
            assert!(config::get().dock_apps[1].ends_with("\\b.txt") && config::get().dock_apps.len() == 2);
            // Sur une appli : elle ouvre le fichier, et rien n'est ajouté au dock. (FERRISDESK_TEMOIN :
            // un programme sans fenêtre, qui écrit ce qu'il a reçu à côté de lui.)
            let temoin = e.0.join("Temoin.exe");
            std::fs::copy(std::env::var("FERRISDESK_TEMOIN").unwrap(), &temoin).unwrap();
            config::update(|c| c.dock_apps.insert(0, temoin.display().to_string()));
            with(|d| (d.refresh(), d.start_anim()));
            assert_eq!(glisser("b.txt", 1), DROPEFFECT_COPY);
            let recu = e.0.join("recu.txt");
            for _ in 0..100 {
                if !recu.exists() {
                    pomper(50);
                }
            }
            pomper(100);
            assert!(std::fs::read_to_string(&recu).unwrap().ends_with("b.txt"));
            assert!(e.0.join("b.txt").exists() && config::get().dock_apps.len() == 3);
            // Un programme lâché dessus est gardé, comme avant.
            assert_eq!(glisser("Temoin.exe", 1), DROPEFFECT_LINK);
            assert_eq!(config::get().dock_apps.len(), 3, "déjà gardé");
            // Attendre dessus montre sa fenêtre.
            let sa = CreateWindowExW(WS_EX_LEFT, w!("STATIC"), w!("essai"), WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MINIMIZE, 0, 0, 200, 200, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            assert!(IsIconic(sa).as_bool());
            let data = stash::donnees(&[e.0.join("b.txt")]).unwrap();
            let mut ef = tous;
            t.DragEnter(&data, cles, vers(1), &mut ef).unwrap();
            let debut = Instant::now();
            let mut quand = None;
            while quand.is_none() && debut.elapsed().as_millis() < 3000 {
                with(|d| {
                    if let Kind::App { wins, .. } = &mut d.items[1].kind {
                        *wins = vec![sa];
                    }
                });
                ef = tous;
                t.DragOver(cles, vers(1), &mut ef).unwrap();
                pomper(15);
                quand = (!IsIconic(sa).as_bool()).then(|| debut.elapsed().as_millis());
            }
            println!("fenêtre montrée après {quand:?} ms");
            assert!(quand.is_some_and(|q| q >= 700));
            t.DragLeave().unwrap();
            assert!(with(|d| d.ressort.is_none() && d.essai.is_none()).unwrap());
            let _ = DestroyWindow(sa);
            config::update(|c| {
                c.dock_apps.remove(0);
            });
            with(|d| (d.refresh(), d.start_anim()));
            pomper(300);
            // Un clic montre le contenu, un second le referme.
            let clic = |i: usize| {
                // La souris vient de passer : le dock, qui se masque tout seul, est là.
                with(|d| {
                    d.left_at = Some(Instant::now());
                    d.start_anim();
                });
                pomper(400);
                let r = with(|d| d.rects[i]).unwrap();
                let l = LPARAM(((r.1 + r.3 / 2.0) as isize) << 16 | (r.0 + r.2 / 2.0) as isize);
                let _ = PostMessageW(h, WM_LBUTTONDOWN, WPARAM(1), l);
                let _ = PostMessageW(h, WM_LBUTTONUP, WPARAM(0), l);
                pomper(300);
            };
            let dossier = with(|d| d.items.iter().position(|i| i.name == "Projets").unwrap()).unwrap();
            clic(dossier);
            assert!(panneau::ouvert());
            clic(dossier);
            assert!(!panneau::ouvert());
            destroy(h);
            config::update(|c| c.dock_apps.clear());
        })
        .join()
        .unwrap();
    }

    /// Combien coûtent les fils de fond, l'un après l'autre (ils ne font que lire) :
    /// `cargo test cout_fils -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cout_fils() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let temps = || unsafe {
            let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).unwrap();
            let v = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e4;
            v(k) + v(u)
        };
        let mut avant = 0.0;
        let fils: [(&str, fn()); 5] = [("rien", || ()), ("corbeille", pastilles::suivre_corbeille), ("lecture", || media::start(HWND::default(), 0)), ("notifications", || crate::notifs::start(HWND::default(), 0)), ("mesures", crate::sysinfo::start_perf)];
        for (nom, f) in fils {
            f();
            std::thread::sleep(std::time::Duration::from_secs(3)); // le démarrage ne compte pas
            let t = temps();
            std::thread::sleep(std::time::Duration::from_secs(8));
            let p = (temps() - t) / 80.0;
            println!("{nom:<16}{:.2} % d'un coeur", p - avant);
            avant = p;
        }
    }

    /// Combien coûte chaque travail fait en permanence, au repos (lit les fenêtres ouvertes, n'en
    /// montre et n'en change aucune) : `cargo test --release cout_repos -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cout_repos() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        crate::sysinfo::start_perf();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let mesurer = |nom: &str, par_seconde: f32, f: &mut dyn FnMut()| {
            f(); // les caches se remplissent
            let t = Instant::now();
            let mut n = 0;
            while n < 5 || t.elapsed().as_millis() < 400 {
                f();
                n += 1;
            }
            let us = t.elapsed().as_micros() as f32 / n as f32;
            println!("{nom:<28}{us:>9.0} us  x{par_seconde:>5}/s = {:.2} % d'un coeur", us * par_seconde / 1e4);
        };
        mesurer("config::get", 1.0, &mut || drop(config::get()));
        mesurer("app_windows", 1.0, &mut || drop(app_windows()));
        mesurer("écrans", 4.0, &mut || drop(ecrans::tous()));
        mesurer("volume", 1.0, &mut || _ = std::hint::black_box(media::volume()));
        mesurer("barres de Windows", 2.0, &mut || drop(taskbars()));
        mesurer("réserve", 0.5, &mut || drop(stash::list()));
        for e in ecrans::tous() {
            let mut d = Dock::nouveau(HWND::default(), &e.cle);
            d.relayout();
            d.refresh();
            d.draw();
            println!("-- écran {}x{}, {} icônes, {} tuiles", d.canvas.w, d.canvas.h, d.items.len(), d.fonds.len());
            mesurer("plein écran ?", 2.0, &mut || _ = std::hint::black_box(crate::ilot::fullscreen_app(&d.mon)));
            mesurer("refresh", 1.0, &mut || d.refresh());
            mesurer("draw (animations)", 0.0, &mut || d.draw());
            mesurer("draw_si_change", 1.0, &mut || d.draw_si_change());
            for (n, t) in d.tuiles.clone().iter().enumerate() {
                let mut c = Canvas::new(200, 100);
                mesurer(&format!("  icône {n} {}", t.nom), 0.0, &mut || perf::icone(&mut c, &mut d.text, t, 50.0, 50.0, 40.0, [255; 3], 1.0));
                mesurer("  avec son texte", 0.0, &mut || perf::tuile_dock(&mut c, &mut d.text, t, 10.0, 50.0, 72.0, [255; 3]));
            }
            mesurer("animer_perf (sans présenter)", 20.0, &mut || d.animer_perf());
        }
    }

    /// Dessine le dock de chaque écran hors écran :
    /// `FERRISDESK_RENDU=dossier cargo test rendu -- --ignored`
    #[test]
    #[ignore]
    fn rendu_dock() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        pastilles::suivre_corbeille();
        std::thread::sleep(std::time::Duration::from_secs(2));
        for (n, e) in ecrans::tous().iter().enumerate() {
            let mut d = Dock::nouveau(HWND::default(), &e.cle);
            d.relayout();
            d.refresh();
            println!("ecran {n} : {}", d.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" | "));
            // Quelques pastilles d'exemple, pour juger de leur allure.
            let exemples = [Pastille::Nombre(3), Pastille::Nombre(128), Pastille::Point];
            for (it, p) in d.items.iter_mut().filter(|i| matches!(i.kind, Kind::App { .. })).zip(exemples) {
                it.badge = Some(p);
            }
            d.draw();
            crate::render::enregistrer(&d.canvas, &format!("dock{n}"));
        }
    }
}
