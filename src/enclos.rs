//! Enclos : des cadres en verre dépoli posés sur le bureau, qui regroupent
//! des fichiers.
//!
//! Deux sortes d'enclos :
//! - un enclos « groupe » range ses fichiers dans son propre dossier,
//!   %LOCALAPPDATA%\Ferrisdesk\Enclos\<id> : ils quittent le bureau et vivent dans l'enclos ;
//! - un enclos « dossier » montre le contenu d'un dossier existant (Téléchargements...).
//!
//! On y glisse des fichiers depuis le bureau ou l'Explorateur, et on les en sort
//! par un vrai glisser-déposer Windows (vers le bureau, un autre enclos, une appli).
//! Double-clic sur le titre : l'enclos se replie. Double-clic sur le bureau vide :
//! tous les enclos (et les icônes) se cachent ou reviennent.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, Couleur, Effet, TailleIcones, COULEURS};
use crate::i18n::tr;
use crate::render::{Canvas, Text};
use crate::menu_shell::{self, Choix};
use crate::titre::{Cote, Rendu, Style};
use crate::{devant, glisser, reglages, stash, Surface};

mod onglets;
use onglets::Onglet;

/// Message envoyé à la fenêtre principale par le crochet souris : double-clic quelque part.
pub const WM_DESKTOP_DBLCLK: u32 = WM_APP + 4;
/// Commande d'enclos demandée depuis les réglages (wparam = `Cmd`).
pub const WM_ENCLOS_CMD: u32 = WM_APP + 5;
/// Bouton gauche enfoncé / relâché quelque part (pour dessiner un enclos sur le bureau).
pub const WM_DESKTOP_DOWN: u32 = WM_APP + 7;
pub const WM_DESKTOP_UP: u32 = WM_APP + 8;
/// Clic droit quelque part (voir `demarrer_epingler`).
pub const WM_CLIC_DROIT: u32 = WM_APP + 74;
/// Fin du renommage d'un enclos (wparam = 1 : valider, 0 : annuler).
const WM_RENAME_DONE: u32 = WM_APP + 6;

pub const CMD_NEW: usize = 1;
pub const CMD_NEW_FOLDER: usize = 2;
pub const CMD_TIDY: usize = 3;
pub const CMD_TOGGLE: usize = 4;
/// Couleur de tous les enclos (+ rang dans `COULEURS`).
pub const CMD_COULEUR: usize = 100;

const PEEK_TIMER: usize = 7;
const ANIM_TIMER: usize = 8;
const HOVER_TIMER: usize = 9;
/// Durée des animations de repli, en millisecondes.
const ANIM_MS: f32 = 190.0;

// ---------------------------------------------------------------------------
// Données enregistrées (enclos.json)

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Regle {
    Aucune,
    Images,
    Documents,
    Videos,
    Musique,
    Archives,
    Raccourcis,
    Dossiers,
}

const REGLES: [Regle; 8] = [Regle::Aucune, Regle::Images, Regle::Documents, Regle::Videos, Regle::Musique, Regle::Archives, Regle::Raccourcis, Regle::Dossiers];

impl Regle {
    fn label(self) -> &'static str {
        match self {
            Regle::Aucune => tr("Aucune", "None"),
            Regle::Images => tr("Images", "Pictures"),
            Regle::Documents => tr("Documents", "Documents"),
            Regle::Videos => tr("Vidéos", "Videos"),
            Regle::Musique => tr("Musique", "Music"),
            Regle::Archives => tr("Archives (zip, rar...)", "Archives (zip, rar...)"),
            Regle::Raccourcis => tr("Raccourcis et programmes", "Shortcuts and programs"),
            Regle::Dossiers => tr("Dossiers", "Folders"),
        }
    }

    fn matches(self, p: &Path) -> bool {
        if self == Regle::Dossiers {
            return p.is_dir();
        }
        if self == Regle::Aucune || p.is_dir() {
            return false;
        }
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let list: &[&str] = match self {
            Regle::Images => &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "heic", "svg", "ico", "psd", "raw", "avif"],
            Regle::Documents => &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "txt", "rtf", "md", "csv", "epub"],
            Regle::Videos => &["mp4", "mkv", "avi", "mov", "wmv", "webm", "flv", "m4v"],
            Regle::Musique => &["mp3", "wav", "flac", "ogg", "m4a", "aac", "wma", "opus"],
            Regle::Archives => &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso"],
            Regle::Raccourcis => &["lnk", "url", "exe", "msi", "bat", "cmd", "appref-ms"],
            _ => &[],
        };
        list.contains(&ext.as_str())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct EnclosData {
    pub id: u64,
    pub nom: String,
    /// `None` : enclos « groupe » (son propre dossier). Sinon : vue d'un dossier existant.
    pub dossier: Option<PathBuf>,
    pub regle: Regle,
    pub teinte: Couleur,
    pub replie: bool,
    /// Verrouillée : ne bouge plus et ne change plus de taille.
    pub verrouille: bool,
    /// Ses onglets (vide : pas d'onglets), et celui qui est affiché.
    pub onglets: Vec<Onglet>,
    pub actif: usize,
    /// Police, taille, alignement et visibilité du titre, propres à cet enclos.
    pub titre: Style,
    /// Position et taille [x, y, largeur, hauteur] par résolution d'écran (« 2560x1440 »).
    pub places: HashMap<String, [i32; 4]>,
}

impl Default for EnclosData {
    fn default() -> Self {
        Self { id: 0, nom: String::new(), dossier: None, regle: Regle::Aucune, teinte: Couleur::Noir, replie: false, verrouille: false, onglets: Vec::new(), actif: 0, titre: Style::default(), places: HashMap::new() }
    }
}

impl EnclosData {
    /// Dossier dont l'enclos montre le contenu.
    fn dir(&self) -> PathBuf {
        self.vue().dir()
    }

    /// Barre de titre masquée : le choix de cet enclos, sinon celui des réglages.
    fn titre_masque(&self) -> bool {
        self.titre.masque.unwrap_or_else(|| config::get().enclos_titre_masque)
    }

    /// Pas de barre de titre à l'écran. (Avec des onglets elle reste : c'est elle qui les porte.)
    fn sans_barre(&self) -> bool {
        self.onglets.is_empty() && self.titre_masque()
    }

    /// Titre masqué : le montrer au passage de la souris ?
    fn titre_survol(&self) -> bool {
        self.titre.survol.unwrap_or_else(|| config::get().enclos_titre_survol)
    }

    /// Hauteur de la barre de titre, en pixels.
    fn barre(&self, scale: f32) -> f32 {
        self.titre.barre() * scale
    }

    /// Le contenu affiché est-il un « groupe » (son propre dossier) ?
    pub fn is_group(&self) -> bool {
        self.vue().is_group()
    }
}

fn store_path() -> PathBuf {
    stash::app_dir().join("enclos.json")
}

fn load_all() -> Vec<EnclosData> {
    std::fs::read_to_string(store_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Les enclos et onglets « groupe » (nom de leur dossier).
pub fn groupes() -> Vec<String> {
    load_all().iter().flat_map(|d| d.contenus()).filter(|d| d.is_group()).map(|d| d.id.to_string()).collect()
}

fn save_all(list: &[EnclosData]) {
    let _ = std::fs::create_dir_all(stash::app_dir());
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(store_path(), t);
    }
}

/// Clé de la résolution actuelle (tout le bureau virtuel, tous écrans compris).
pub(crate) fn res_key() -> String {
    unsafe { format!("{}x{}", GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) }
}

/// Place de l'enclos pour cette résolution ; sinon, mise à l'échelle depuis une autre.
fn place_for(d: &EnclosData) -> Option<[i32; 4]> {
    place_in(&d.places)
}

/// Place pour la résolution actuelle, ou mise à l'échelle depuis une autre résolution.
pub(crate) fn place_in(places: &HashMap<String, [i32; 4]>) -> Option<[i32; 4]> {
    let key = res_key();
    if let Some(r) = places.get(&key) {
        return Some(*r);
    }
    let (cw, ch) = parse_key(&key)?;
    places.iter().find_map(|(k, r)| {
        let (w, h) = parse_key(k)?;
        let (fx, fy) = (cw as f32 / w as f32, ch as f32 / h as f32);
        Some([(r[0] as f32 * fx) as i32, (r[1] as f32 * fy) as i32, r[2], r[3]])
    })
}

fn parse_key(k: &str) -> Option<(i32, i32)> {
    let (a, b) = k.split_once('x')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

// ---------------------------------------------------------------------------
// État en mémoire

struct Enclos {
    data: EnclosData,
    hwnd: HWND,
    scale: f32,
    listing: Vec<PathBuf>,
    items: Vec<stash::Item>,
    canvas: Canvas,
    surface: Surface,
    scroll: f32,
    hover: Option<usize>,
    /// Élément sous la souris au moment du clic (et position), pour lancer un glisser.
    press: Option<(usize, i32, i32)>,
    /// Enclos repliée, dépliée le temps du survol.
    peek: bool,
    edit: HWND,
    /// L'élément qu'on renomme avec `edit` (sinon : le titre de l'enclos).
    renomme: Option<PathBuf>,
    /// Animation de hauteur en cours : (départ, arrivée, instant de départ).
    anim: Option<(f32, f32, std::time::Instant)>,
    /// Défilement visé (le défilement réel le rejoint en douceur).
    scroll_target: f32,
    /// Bouton du titre sous la souris / enfoncé : 1 = replier, 2 = cadenas.
    btn_hover: u8,
    btn_press: u8,
    /// La souris est sur l'enclos (pour la barre de titre qui se cache).
    hover_in: bool,
    /// Visibilité de la barre de titre, de 0 à 1 (animée).
    title_t: f32,
    bande: onglets::Bande,
    /// Titre déjà dessiné (refait seulement s'il change).
    rendu: Option<Rendu>,
}

struct State {
    enclos: Vec<Enclos>,
    text: Text,
    hidden: bool,
    main: HWND,
    /// Fichiers déjà vus sur le bureau (pour ne ranger que les nouveaux).
    seen: HashSet<PathBuf>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn with_enclos<R>(hwnd: HWND, f: impl FnOnce(&mut Enclos, &mut Text) -> R) -> Option<R> {
    with(|st| {
        let State { enclos, text, .. } = st;
        enclos.iter_mut().find(|f| f.hwnd == hwnd).map(|fe| f(fe, text))
    })
    .flatten()
}

fn save_state(st: &State) {
    save_all(&st.enclos.iter().map(|f| f.data.clone()).collect::<Vec<_>>());
}

fn save() {
    with(|st| save_state(st));
}

/// Écrit l'état actuel dans enclos.json (pour une sauvegarde).
pub fn enregistrer() {
    save();
}

// ---------------------------------------------------------------------------
// Démarrage, arrêt

static MAIN: AtomicIsize = AtomicIsize::new(0);
static HOOK: AtomicIsize = AtomicIsize::new(0);

fn classe() {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskEnclos"),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

pub fn init(main: HWND) {
    MAIN.store(main.0 as isize, Ordering::Relaxed);
    classe();
    // Les icônes du bureau ont pu rester cachées si Ferrisdesk a été fermé de force.
    show_desktop_icons(true);
    let seen = stash::list_dir(&stash::desktop_dir()).into_iter().collect();
    let st = State { enclos: Vec::new(), text: Text::new(), hidden: false, main, seen };
    ST.with(|s| *s.borrow_mut() = Some(st));
    for d in load_all() {
        open_window(d);
    }
    update_hook();
}

pub fn shutdown() {
    devant::quitter();
    show_desktop_icons(true);
    let h = HOOK.swap(0, Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h as *mut c_void));
        }
    }
    with(|st| {
        save_state(st);
        for f in &st.enclos {
            unsafe {
                glisser::refuser(f.hwnd);
                let _ = DestroyWindow(f.hwnd);
            }
        }
        st.enclos.clear();
    });
}

/// Les réglages des enclos ont changé : on redessine et on réapplique l'effet.
pub fn config_changed() {
    update_hook();
    for h in hwnds() {
        unsafe {
            apply_effect(h);
            let _ = InvalidateRect(h, None, false);
            SetTimer(h, ANIM_TIMER, 8, None); // la barre de titre suit l'option « au survol »
        }
    }
}

thread_local! {
    /// Fenêtres actuellement découpées par le rabat (enclos ou widget → zone retirée).
    static CLIPPED: RefCell<HashMap<isize, RECT>> = RefCell::new(HashMap::new());
    static LAST_SQUARE: std::cell::Cell<Option<RECT>> = const { std::cell::Cell::new(None) };
}

/// Refait la découpe (après avoir déplacé un enclos ou un widget).
pub fn reclip() {
    corner_clip(LAST_SQUARE.with(|c| c.get()));
}

/// Le rabat replie le coin de la page : les enclos et widgets posés dans ce
/// coin sont découpés comme le reste du bureau. `square` : la zone du coin
/// couverte par le rabat (écran), ou `None` si rien n'est couvert.
pub fn corner_clip(square: Option<RECT>) {
    LAST_SQUARE.with(|c| c.set(square));
    let mut wins = hwnds();
    wins.extend(crate::widgets::hwnds());
    CLIPPED.with(|c| {
        let mut c = c.borrow_mut();
        for h in wins {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(h, &mut r);
            }
            let hit = square.filter(|q| q.left < r.right && q.right > r.left && q.top < r.bottom && q.bottom > r.top);
            let key = h.0 as isize;
            match hit {
                Some(q) => {
                    let local = RECT { left: q.left - r.left, top: q.top - r.top, right: q.right - r.left, bottom: q.bottom - r.top };
                    if c.get(&key) == Some(&local) {
                        continue;
                    }
                    unsafe {
                        let full = CreateRectRgn(0, 0, r.right - r.left, r.bottom - r.top);
                        let cut = CreateRectRgn(local.left, local.top, local.right, local.bottom);
                        CombineRgn(full, full, cut, RGN_DIFF);
                        let _ = DeleteObject(cut);
                        SetWindowRgn(h, full, true); // Windows garde la région
                    }
                    c.insert(key, local);
                }
                None => {
                    if c.remove(&key).is_some() {
                        unsafe {
                            SetWindowRgn(h, HRGN::default(), true);
                        }
                    }
                }
            }
        }
    });
}

pub(crate) fn hwnds() -> Vec<HWND> {
    with(|st| st.enclos.iter().map(|f| f.hwnd).collect()).unwrap_or_default()
}

pub fn hidden() -> bool {
    with(|st| st.hidden).unwrap_or(false)
}

/// La couleur des enclos, s'ils ont tous la même (sans enclos : celle du prochain).
pub fn couleur_commune() -> Option<Couleur> {
    let l: Vec<Couleur> = with(|st| st.enclos.iter().map(|f| f.data.teinte).collect()).unwrap_or_default();
    let c = l.first().copied().unwrap_or(config::get().enclos_couleur);
    l.iter().all(|x| *x == c).then_some(c)
}

fn tout_colorer(c: Couleur) {
    config::update(|k| k.enclos_couleur = c);
    with(|st| st.enclos.iter_mut().for_each(|f| f.data.teinte = c));
    save();
    config_changed();
    reglages::refresh();
}

/// Commande venue des réglages ou du menu.
pub fn command(cmd: usize) {
    match cmd {
        CMD_NEW => create(None),
        CMD_NEW_FOLDER => {
            devant::quitter(); // la question s'ouvrirait derrière
            let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
            if let Some(p) = stash::pick_folder(main, tr("Dossier à afficher dans l'enclos", "Folder to show in the pen")) {
                create(Some(p));
            }
        }
        CMD_TIDY => tidy_desktop(false),
        CMD_TOGGLE => toggle_hidden(),
        n => {
            if let Some(c) = n.checked_sub(CMD_COULEUR).and_then(|i| COULEURS.get(i)) {
                tout_colorer(*c);
            }
        }
    }
}

/// Crée un enclos. `folder` : un enclos qui montre ce dossier ; sinon un enclos groupe.
pub fn create(folder: Option<PathBuf>) {
    create_at(folder, None, &[]);
}

/// Crée un enclos à cette place (écran), et y range ces fichiers.
pub fn create_at(folder: Option<PathBuf>, place: Option<[i32; 4]>, files: &[PathBuf]) {
    let Some((id, n)) = with(|st| (onglets::nouvel_id(st), st.enclos.len() as i32)) else { return };
    let nom = match &folder {
        Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()),
        None => tr("Nouvel enclos", "New pen").to_string(),
    };
    let mut d = EnclosData { id, nom, dossier: folder, teinte: config::get().enclos_couleur, ..Default::default() };
    unsafe {
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let s = GetDpiForWindow(HWND(MAIN.load(Ordering::Relaxed) as *mut c_void)).max(96) as f32 / 96.0;
        let off = (n % 8) * (32.0 * s) as i32;
        let r = place.unwrap_or([work.left + (60.0 * s) as i32 + off, work.top + (60.0 * s) as i32 + off, (360.0 * s) as i32, (260.0 * s) as i32]);
        d.places.insert(res_key(), r);
    }
    let dir = d.dir();
    open_window(d);
    save();
    if !files.is_empty() {
        let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
        stash::move_to(main, files, &dir);
        refresh_all();
    }
}

fn open_window(d: EnclosData) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let r = place_for(&d).unwrap_or([100, 100, 360, 260]);
        let name: Vec<u16> = d.nom.encode_utf16().chain(std::iter::once(0)).collect();
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskEnclos"), PCWSTR(name.as_ptr()), WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN, r[0], r[1], r[2], r[3], HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let title_t = if d.sans_barre() { 0.0 } else { 1.0 };
        let f = Enclos {
            data: d,
            hwnd,
            scale,
            listing: Vec::new(),
            items: Vec::new(),
            canvas: Canvas::new(1, 1),
            surface: Surface::new(1, 1),
            scroll: 0.0,
            hover: None,
            press: None,
            peek: false,
            edit: HWND::default(),
            renomme: None,
            anim: None,
            scroll_target: 0.0,
            btn_hover: 0,
            btn_press: 0,
            hover_in: false,
            title_t,
            rendu: None,
            bande: Default::default(),
        };
        let hidden = with(|st| {
            st.enclos.push(f);
            st.hidden
        })
        .unwrap_or(false);
        apply_effect(hwnd);
        glisser::accepter(hwnd, windows::Win32::System::Ole::DROPEFFECT_MOVE, Some(onglets::survoler));
        refresh(hwnd);
        set_height(hwnd, false);
        if !hidden {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        devant::ranger(hwnd);
    }
}

// ---------------------------------------------------------------------------
// Verre dépoli

/// Applique le fond de l'enclos (verre dépoli, Mica ou opaque), ses coins
/// arrondis, sans bordure.
///
/// Windows rend l'Acrylic et le Mica opaques quand une fenêtre n'est pas active,
/// et un enclos ne l'est jamais : on lui fait donc croire qu'il est toujours
/// actif (voir WM_NCACTIVATE), ce qui garde le verre visible.
unsafe fn apply_effect(hwnd: HWND) {
    let teinte = with_enclos(hwnd, |f, _| f.data.teinte).unwrap_or(Couleur::Noir);
    let c = config::get();
    apply_glass(hwnd, teinte, c.enclos_effet, c.enclos_transparence);
}

/// Le verre (selon l'effet choisi pour les enclos) sur n'importe quelle fenêtre
/// de bureau : enclos et widgets. Le verre de Windows ne sait pas s'effacer : dès que
/// `transparence` (en %) n'est plus nulle, le nôtre le remplace (voir verre.rs).
pub(crate) unsafe fn apply_glass(hwnd: HWND, teinte: Couleur, effet: Effet, transparence: u32) {
    let pose = transparence > 0 && crate::verre::poser_entier(hwnd, effet, 1.0 - transparence as f32 / 100.0);
    if !pose {
        crate::verre::retirer(hwnd);
    }
    let dark: BOOL = (teinte != Couleur::Clair).into();
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
    let backdrop = match effet {
        _ if pose => DWMSBT_NONE,
        Effet::VerreDepoli => DWMSBT_TRANSIENTWINDOW,
        Effet::Flou => DWMSBT_MAINWINDOW,
        Effet::Teinte | Effet::VerreTransparent => DWMSBT_NONE,
    };
    let clair = effet == Effet::VerreTransparent || pose;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as *const c_void, 4);
    // Le cadre étendu porte le verre dépoli et le Mica. Pour une vitre claire, pas de cadre :
    // Windows mélange alors notre image telle quelle avec ce qu'il y a derrière. (Ce mode
    // s'appelle « flou », mais il ne floute que la région donnée, vide ici.)
    let k = if clair { 0 } else { -1 };
    let m = MARGINS { cxLeftWidth: k, cxRightWidth: k, cyTopHeight: k, cyBottomHeight: k };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    let vide = CreateRectRgn(0, 0, -1, -1);
    let flou = DWM_BLURBEHIND { dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION, fEnable: clair.into(), hRgnBlur: vide, fTransitionOnMaximized: FALSE };
    let _ = DwmEnableBlurBehindWindow(hwnd, &flou);
    let _ = DeleteObject(vide);
    let round = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const c_void, 4);
    let none: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &none as *const _ as *const c_void, 4);
    // Toujours « active » aux yeux de Windows.
    SendMessageW(hwnd, WM_NCACTIVATE, WPARAM(1), LPARAM(-1));
    // Pas de bordure visible autour de la fenêtre (Windows 11).
    let zero: u32 = 0;
    let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(37), &zero as *const _ as *const c_void, 4);
}

// ---------------------------------------------------------------------------
// Contenu

fn sizes(scale: f32) -> (f32, f32, f32) {
    // (hauteur du titre, taille d'une case, taille de l'icône)
    let (cell, icon) = match config::get().enclos_icones {
        TailleIcones::Petite => (70.0, 32.0),
        TailleIcones::Moyenne => (86.0, 44.0),
        TailleIcones::Grande => (106.0, 60.0),
    };
    (32.0 * scale, cell * scale, icon * scale)
}

/// Relit le dossier de l'enclos et recharge les éléments qui ont changé.
fn refresh(hwnd: HWND) -> bool {
    with_enclos(hwnd, |f, _| {
        let listing = stash::list_dir(&f.data.dir());
        if listing == f.listing && f.items.len() == listing.len() {
            return false;
        }
        let mut old: HashMap<PathBuf, stash::Item> = f.items.drain(..).map(|it| (it.path.clone(), it)).collect();
        f.items = listing.iter().map(|p| old.remove(p).unwrap_or_else(|| stash::load_item(p.clone()))).collect();
        f.listing = listing;
        f.hover = None;
        true
    })
    .unwrap_or(false)
}

/// Hauteur réelle : juste le titre si l'enclos est replié.
/// `animate` : l'enclos glisse en douceur jusqu'à sa nouvelle hauteur.
unsafe fn set_height(hwnd: HWND, animate: bool) {
    let Some((rolled, full, title_h)) = with_enclos(hwnd, |f, _| (f.data.replie && !f.peek, place_for(&f.data), f.data.barre(f.scale))) else { return };
    let mut r = RECT::default();
    let _ = GetWindowRect(hwnd, &mut r);
    let cur = (r.bottom - r.top) as f32;
    let target = if rolled { title_h } else { full.map(|p| p[3]).unwrap_or(r.bottom - r.top) as f32 };
    if animate && (target - cur).abs() > 2.0 {
        with_enclos(hwnd, |f, _| f.anim = Some((cur, target, std::time::Instant::now())));
        SetTimer(hwnd, ANIM_TIMER, 8, None);
    } else {
        with_enclos(hwnd, |f, _| f.anim = None);
        let _ = SetWindowPos(hwnd, HWND::default(), 0, 0, r.right - r.left, target as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    let _ = InvalidateRect(hwnd, None, false);
}

/// Une image de l'animation (hauteur et défilement). Renvoie faux quand tout est fini.
unsafe fn anim_step(hwnd: HWND) -> bool {
    let Some((h, scroll_moving)) = with_enclos(hwnd, |f, _| {
        let h = f.anim.map(|(a, b, t0)| {
            let t = (t0.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3); // ralentit à l'arrivée
            if t >= 1.0 {
                f.anim = None;
            }
            a + (b - a) * e
        });
        let diff = f.scroll_target - f.scroll;
        let mut moving = diff.abs() > 0.5;
        f.scroll = if moving { f.scroll + diff * 0.28 } else { f.scroll_target };
        // Barre de titre qui apparaît / se cache en glissant.
        let tt = if f.title_wanted() { 1.0 } else { 0.0 };
        if (tt - f.title_t).abs() > 0.01 {
            f.title_t += (tt - f.title_t) * 0.25;
            moving = true;
        } else {
            f.title_t = tt;
        }
        // Le contenu d'un autre onglet arrive en glissant.
        if f.bande.glisse.abs() > 0.02 {
            f.bande.glisse *= 0.74;
            moving = true;
        } else {
            f.bande.glisse = 0.0;
        }
        (h, moving)
    }) else {
        return false;
    };
    if let Some(h) = h {
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        let _ = SetWindowPos(hwnd, HWND::default(), 0, 0, r.right - r.left, h.round() as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    let _ = InvalidateRect(hwnd, None, false);
    let _ = UpdateWindow(hwnd);
    h.is_some() || scroll_moving
}

fn locked(f: &Enclos) -> bool {
    f.data.verrouille || config::get().enclos_verrou
}

/// Boutons du titre (coordonnées client) : (replier, cadenas). Le cadenas
/// disparaît sur un enclos très étroite.
fn title_buttons(w: f32, barre: f32, scale: f32) -> ((f32, f32, f32, f32), Option<(f32, f32, f32, f32)>) {
    let b = 22.0 * scale;
    let y = (barre - b) / 2.0;
    let roll = (w - b - 6.0 * scale, y, b, b);
    let lock = (w > 150.0 * scale).then(|| (w - 2.0 * b - 8.0 * scale, y, b, b));
    (roll, lock)
}

fn in_rect(r: (f32, f32, f32, f32), x: i32, y: i32) -> bool {
    let (x, y) = (x as f32, y as f32);
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// Bouton du titre sous ce point : 1 = replier, 2 = cadenas, 3 = nouvel onglet, 0 = aucun.
fn button_at(f: &Enclos, x: i32, y: i32) -> u8 {
    if f.title_t < 0.5 {
        return 0;
    }
    let (roll, lock) = title_buttons(f.canvas.w as f32, f.data.barre(f.scale), f.scale);
    if in_rect(roll, x, y) {
        1
    } else if lock.is_some_and(|l| in_rect(l, x, y)) {
        2
    } else if f.bouton_plus().is_some_and(|p| in_rect(p, x, y)) {
        3
    } else {
        0
    }
}

impl Enclos {
    fn rolled(&self) -> bool {
        self.data.replie && !self.peek
    }

    /// La barre de titre doit-elle être visible ? Toujours, sauf si elle est masquée :
    /// elle n'apparaît alors qu'au survol (si l'option est cochée), quand l'enclos est
    /// replié (le titre sert d'étiquette) ou pendant qu'on le renomme.
    fn title_wanted(&self) -> bool {
        !self.data.sans_barre() || (self.data.titre_survol() && self.hover_in) || self.data.replie || (!self.edit.is_invalid() && self.bande.renomme.is_none() && self.renomme.is_none())
    }

    /// Titre masqué et sans survol : une fine zone invisible en haut sert encore à
    /// déplacer l'enclos (le menu clic droit donne le reste : renommer, replier…).
    fn drag_strip(&self) -> f32 {
        if self.data.sans_barre() && !self.data.titre_survol() && !self.data.replie {
            14.0 * self.scale
        } else {
            0.0
        }
    }

    /// Début du contenu : sous la barre de titre, ou tout en haut quand la
    /// barre n'apparaît qu'au survol (elle passe alors par-dessus les icônes).
    fn top(&self) -> f32 {
        if self.data.sans_barre() && !self.data.replie { 0.0 } else { self.data.barre(self.scale) }
    }

    /// Hauteur actuelle de la barre de titre (elle glisse quand elle se cache).
    fn title_h(&self) -> f32 {
        self.data.barre(self.scale) * self.title_t
    }

    /// Rectangle (x, y) de chaque case, en coordonnées client (sans le défilement).
    fn cells(&self) -> (Vec<(f32, f32)>, f32) {
        let (_, cell, _) = sizes(self.scale);
        let title_h = self.top();
        let pad = 8.0 * self.scale;
        let w = self.canvas.w as f32;
        let cols = (((w - pad * 2.0) / cell).floor() as usize).max(1);
        let col_w = (w - pad * 2.0) / cols as f32;
        let mut out = Vec::new();
        for i in 0..self.items.len() {
            let (c, r) = (i % cols, i / cols);
            out.push((pad + c as f32 * col_w + (col_w - cell) / 2.0, title_h + pad + r as f32 * cell));
        }
        let rows = self.items.len().div_ceil(cols);
        (out, title_h + pad * 2.0 + rows as f32 * cell)
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.rolled() || (y as f32) < self.top() {
            return None;
        }
        let (_, cell, _) = sizes(self.scale);
        let (cells, _) = self.cells();
        let (x, y) = (x as f32, y as f32 + self.scroll);
        cells.iter().position(|&(cx, cy)| x >= cx && x < cx + cell && y >= cy && y < cy + cell)
    }

    fn max_scroll(&self) -> f32 {
        let (_, total) = self.cells();
        (total - self.canvas.h as f32).max(0.0)
    }

    fn paint(&mut self, text: &mut Text) {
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
        let s = self.scale;
        let cfg = config::get();
        let tint = self.data.teinte.rgb();
        let fg = self.data.teinte.texte();
        let alpha = cfg.enclos_effet.voile(cfg.enclos_opacite) * config::reste(cfg.enclos_transparence);
        let clair = cfg.enclos_effet == Effet::VerreTransparent;
        // Sans flou derrière, le texte a besoin d'une ombre plus marquée.
        let ombre = if clair || cfg.enclos_transparence >= 40 { 0.85 } else { 0.55 };
        let (_, cell, icon_px) = sizes(s);
        let rolled = self.rolled();
        let top = self.top();
        let (wf, hf) = (w as f32, h as f32);
        let shadow = fg[0] > 128;
        {
            let c = &mut self.canvas;
            c.px.fill(0);
            c.fill_round_rect(0.0, 0.0, wf, hf, 0.0, tint, alpha);
            // Liseré très discret (plus de contour blanc marqué).
            let edge = [255, 255, 255];
            c.fill_round_rect(0.0, 0.0, wf, 1.0, 0.0, edge, 0.06);
            c.fill_round_rect(0.0, hf - 1.0, wf, 1.0, 0.0, edge, 0.04);
            c.fill_round_rect(0.0, 0.0, 1.0, hf, 0.0, edge, 0.05);
            c.fill_round_rect(wf - 1.0, 0.0, 1.0, hf, 0.0, edge, 0.05);
            if clair && cfg.enclos_transparence < 100 {
                c.reflets(s);
            }
        }

        if !rolled {
            let max = self.max_scroll();
            self.scroll = self.scroll.clamp(0.0, max);
            self.scroll_target = self.scroll_target.clamp(0.0, max);
            let scroll = self.scroll;
            let clip = move |_x: i32, y: i32| y as f32 >= top && y < h;
            let (cells, total) = self.cells();
            // Un autre onglet arrive : son contenu glisse jusqu'à sa place.
            let (dx, vu) = (self.bande.glisse * 46.0 * s, 1.0 - self.bande.glisse.abs());
            let c = &mut self.canvas;
            if self.items.is_empty() {
                let msg = if self.data.is_group() { tr("Glisse des fichiers ici", "Drop files here") } else { tr("Dossier vide", "Empty folder") };
                let tw = text.measure(msg, 12.0 * s);
                text.draw(c, (wf - tw) / 2.0 + dx, top + (hf - top) / 2.0 - 10.0 * s, msg, 12.0 * s, fg, 0.6 * vu, &clip);
            }
            let font = 11.5 * s;
            for (i, &(cx, cy)) in cells.iter().enumerate() {
                let (cx, cy) = (cx + dx, cy - scroll);
                if cy > hf || cy + cell < top {
                    continue;
                }
                if self.hover == Some(i) {
                    let t = (cy + 2.0 * s).max(top);
                    let bot = cy + cell - 2.0 * s;
                    if bot > t {
                        c.fill_round_rect(cx + 2.0 * s, t, cell - 4.0 * s, bot - t, 6.0 * s, [255, 255, 255], 0.14);
                    }
                }
                let it = &self.items[i];
                if let Some(icon) = &it.icon {
                    c.draw_image(icon, (cx + (cell - icon_px) / 2.0) as i32, (cy + 6.0 * s) as i32, icon_px as i32, vu, &clip);
                }
                let lines = text.wrap2(&it.name, font, cell - 6.0 * s);
                for (k, line) in lines.iter().enumerate() {
                    let lw = text.measure(line, font);
                    let x = cx + (cell - lw) / 2.0;
                    let y = cy + 6.0 * s + icon_px + 3.0 * s + k as f32 * font * 1.22;
                    if shadow {
                        text.draw(c, x + 1.0, y + 1.0, line, font, [0, 0, 0], ombre * vu, &clip);
                    }
                    text.draw(c, x, y, line, font, fg, vu, &clip);
                }
            }
            // Barre de défilement
            if max > 0.0 {
                let view = hf - top;
                let bar_h = (view * view / (total - top)).max(24.0 * s);
                let bar_y = top + (view - bar_h) * (scroll / max);
                c.fill_round_rect(wf - 6.0 * s, bar_y + 2.0 * s, 3.0 * s, bar_h - 4.0 * s, 1.5 * s, fg, 0.35);
            }
        }

        // Barre de titre, dessinée en dernier : avec l'option « au survol », elle
        // glisse depuis le haut PAR-DESSUS les icônes, qui ne bougent pas.
        self.draw_title(text, tint, fg, alpha, shadow);
        self.blit();
    }

    fn draw_title(&mut self, text: &mut Text, tint: [u8; 3], fg: [u8; 3], alpha: f32, shadow: bool) {
        let (s, wf) = (self.scale, self.canvas.w as f32);
        let cfg = config::get();
        let base = self.data.barre(s);
        let tt = self.title_t;
        if tt < 0.02 {
            return;
        }
        let overlay = self.data.sans_barre() && !self.data.replie;
        // Décalage vertical : la barre descend du haut quand elle apparaît.
        let yo = if overlay { -(1.0 - tt) * base } else { 0.0 };
        let rolled = self.rolled();
        let title = match (rolled, self.data.nom.is_empty()) {
            (true, false) => format!("{}  ·  {}", self.data.nom, self.items.len()),
            (true, true) => self.items.len().to_string(),
            _ => self.data.nom.clone(),
        };
        let dessous = self.fond_du_volet(base);
        // En surimpression, la barre est plus opaque pour bien se détacher des icônes.
        let strip_a = if overlay { (alpha + 0.45).min(0.92) * tt } else { (alpha + 0.18).min(0.95) };
        self.canvas.fill_round_rect(0.0, yo, wf, base, 0.0, tint, strip_a);
        self.draw_onglets(text, base, fg, &dessous);
        let plus_b = self.bouton_plus();
        let c = &mut self.canvas;
        let (roll_b, lock_b) = title_buttons(wf, base, s);
        let is_locked = self.data.verrouille || cfg.enclos_verrou;
        for (k, r) in [(1u8, Some(roll_b)), (2u8, lock_b), (3u8, plus_b)] {
            let Some(r) = r else { continue };
            let r = (r.0, r.1 + yo, r.2, r.3);
            let hot = self.btn_hover == k;
            if hot {
                c.fill_round_rect(r.0, r.1, r.2, r.3, 5.0 * s, [255, 255, 255], 0.16 * tt);
            }
            let op = if hot { 1.0 } else { 0.55 } * tt;
            let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
            let lw = 1.6 * s;
            if k == 1 {
                let d = if self.data.replie { 1.0 } else { -1.0 };
                let (hw, hh) = (5.0 * s, 2.8 * s);
                c.line(cx - hw, cy - hh * d, cx, cy + hh * d, lw, fg, op);
                c.line(cx, cy + hh * d, cx + hw, cy - hh * d, lw, fg, op);
            } else if k == 3 {
                let d = 5.0 * s;
                c.line(cx - d, cy, cx + d, cy, lw, fg, op);
                c.line(cx, cy - d, cx, cy + d, lw, fg, op);
            } else {
                let op = if is_locked { tt } else { op };
                let (bw, bh) = (10.0 * s, 7.5 * s);
                c.fill_round_rect(cx - bw / 2.0, cy - 0.5 * s, bw, bh, 1.6 * s, fg, op);
                let lift = if is_locked { 0.0 } else { 2.5 * s };
                let (ax, top) = (3.2 * s, cy - 6.0 * s - lift);
                c.line(cx - ax, cy, cx - ax, top + 2.5 * s, lw, fg, op);
                c.line(cx + ax, if is_locked { cy } else { cy - lift - 1.0 * s }, cx + ax, top + 2.5 * s, lw, fg, op);
                c.line(cx - ax, top + 2.5 * s, cx - ax * 0.45, top, lw, fg, op);
                c.line(cx - ax * 0.45, top, cx + ax * 0.45, top, lw, fg, op);
                c.line(cx + ax * 0.45, top, cx + ax, top + 2.5 * s, lw, fg, op);
            }
        }
        if !self.data.onglets.is_empty() {
            return; // leurs noms remplacent le titre
        }
        // Place du titre : entre le bord gauche et les boutons. Au centre, la même marge des
        // deux côtés, pour qu'il soit au milieu de l'enclos.
        let bord = 12.0 * s;
        let droite = plus_b.or(lock_b).unwrap_or(roll_b).0 - 8.0 * s;
        let cote = self.data.titre.cote;
        let max_w = if cote == Cote::Centre { wf - 2.0 * (wf - droite) } else { droite - bord };
        self.rendu = Rendu::nouveau(self.rendu.take(), &title, &self.data.titre, s, max_w.max(20.0 * s));
        let Some(r) = &self.rendu else { return };
        let x = match cote {
            Cote::Gauche => bord,
            Cote::Centre => (wf - r.largeur()) / 2.0,
            Cote::Droite => droite - r.largeur(),
        };
        let y = yo + (base - r.hauteur()) / 2.0;
        if shadow {
            let ombre = if cfg.enclos_effet == Effet::VerreTransparent { 0.8 } else { 0.45 };
            r.poser(c, x + 1.0, y + 1.0, [0, 0, 0], ombre * tt);
        }
        r.poser(c, x, y, fg, 0.95 * tt);
    }

    fn blit(&mut self) {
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
}

// ---------------------------------------------------------------------------
// Rangement du bureau

fn desktop_files() -> Vec<PathBuf> {
    stash::list_dir(&stash::desktop_dir())
}

/// Range les fichiers du bureau dans les enclos selon leur règle de tri.
/// `only_new` : seulement les fichiers apparus depuis le dernier passage.
fn tidy_desktop(only_new: bool) {
    let Some((targets, main, seen)) = with(|st| {
        let t: Vec<(Regle, PathBuf)> = st.enclos.iter().flat_map(|f| f.data.contenus()).filter(|o| o.is_group() && o.regle != Regle::Aucune).map(|o| (o.regle, o.dir())).collect();
        (t, st.main, st.seen.clone())
    }) else {
        return;
    };
    let files = desktop_files();
    if targets.is_empty() {
        with(|st| st.seen = files.into_iter().collect());
        return;
    }
    let now = std::time::SystemTime::now();
    let mut moves: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for p in &files {
        if only_new {
            if seen.contains(p) {
                continue;
            }
            // Un fichier encore en cours d'écriture (téléchargement...) attend son tour.
            let recent = std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|d| d.as_secs() < 3);
            if recent || (p.is_file() && std::fs::OpenOptions::new().write(true).open(p).is_err()) {
                continue;
            }
        }
        if let Some((_, dir)) = targets.iter().find(|(r, _)| r.matches(p)) {
            moves.entry(dir.clone()).or_default().push(p.clone());
        }
    }
    for (dir, list) in moves {
        stash::move_to(main, &list, &dir);
    }
    let now_files = desktop_files();
    with(|st| {
        if only_new {
            // Ce qui n'a pas pu être rangé (en cours d'écriture) sera retenté.
            st.seen = now_files.into_iter().filter(|p| st.seen.contains(p) || !targets.iter().any(|(r, _)| r.matches(p))).collect();
        } else {
            st.seen = now_files.into_iter().collect();
        }
    });
    refresh_all();
}

fn refresh_all() {
    let hwnds: Vec<HWND> = with(|st| st.enclos.iter().map(|f| f.hwnd).collect()).unwrap_or_default();
    for h in hwnds {
        if refresh(h) {
            unsafe {
                let _ = InvalidateRect(h, None, false);
            }
        }
    }
}

/// Appelé toutes les 2 secondes par la fenêtre principale.
pub fn poll() {
    refresh_all();
    if config::get().enclos_tri_auto {
        tidy_desktop(true);
    } else {
        // On garde la liste à jour pour ne pas tout ranger d'un coup en activant l'option.
        let files = desktop_files();
        with(|st| st.seen = files.into_iter().collect());
    }
}

// ---------------------------------------------------------------------------
// Masquage rapide (double-clic sur le bureau)

static LAST_CLICK: AtomicU32 = AtomicU32::new(0);
static LAST_X: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_Y: AtomicI32 = AtomicI32::new(i32::MIN);

fn update_hook() {
    let cfg = config::get();
    let want = cfg.enclos_double_clic || cfg.enclos_dessiner || crate::demarrer_epingler::actif();
    let have = HOOK.load(Ordering::Relaxed) != 0;
    unsafe {
        if want && !have {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), hinst, 0) {
                HOOK.store(h.0 as isize, Ordering::Relaxed);
            }
        } else if !want && have {
            let h = HOOK.swap(0, Ordering::Relaxed);
            let _ = UnhookWindowsHookEx(HHOOK(h as *mut c_void));
        }
        if !cfg.enclos_double_clic && hidden() {
            toggle_hidden();
        }
    }
}

/// Crochet souris : repère les doubles-clics et prévient la fenêtre principale.
/// Il ne fait rien d'autre, pour ne jamais ralentir la souris.
unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && (wp.0 as u32 == WM_LBUTTONDOWN || wp.0 as u32 == WM_LBUTTONUP) {
        let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
        let msg = if wp.0 as u32 == WM_LBUTTONDOWN { WM_DESKTOP_DOWN } else { WM_DESKTOP_UP };
        let _ = PostMessageW(main, msg, WPARAM(m.pt.x as u32 as usize), LPARAM(m.pt.y as isize));
    }
    if code >= 0 && wp.0 as u32 == WM_RBUTTONDOWN {
        let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let _ = PostMessageW(HWND(MAIN.load(Ordering::Relaxed) as *mut c_void), WM_CLIC_DROIT, WPARAM(m.pt.x as u32 as usize), LPARAM(m.pt.y as isize));
    }
    if code >= 0 && wp.0 as u32 == WM_LBUTTONDOWN {
        let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let last = LAST_CLICK.load(Ordering::Relaxed);
        let near = (m.pt.x - LAST_X.load(Ordering::Relaxed)).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2 + 1
            && (m.pt.y - LAST_Y.load(Ordering::Relaxed)).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2 + 1;
        if near && m.time.wrapping_sub(last) <= GetDoubleClickTime() {
            LAST_X.store(i32::MIN, Ordering::Relaxed);
            let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
            let _ = PostMessageW(main, WM_DESKTOP_DBLCLK, WPARAM(m.pt.x as u32 as usize), LPARAM(m.pt.y as isize));
        } else {
            LAST_CLICK.store(m.time, Ordering::Relaxed);
            LAST_X.store(m.pt.x, Ordering::Relaxed);
            LAST_Y.store(m.pt.y, Ordering::Relaxed);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wp, lp)
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Le point (écran) est-il sur le bureau lui-même (pas sur une fenêtre) ?
pub(crate) fn on_desktop(x: i32, y: i32) -> Option<HWND> {
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        if h.is_invalid() {
            return None;
        }
        let rc = class_of(GetAncestor(h, GA_ROOT));
        (rc == "Progman" || rc == "WorkerW").then_some(h)
    }
}

/// Y a-t-il une icône du bureau sous ce point ? (LVM_HITTEST dans la
/// liste d'icônes de l'Explorateur, qui vit dans un autre processus.)
fn icon_at(lv: HWND, x: i32, y: i32) -> bool {
    use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows::Win32::System::Memory::{VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE};
    #[repr(C)]
    struct HitInfo {
        pt: POINT,
        flags: u32,
        item: i32,
        sub: i32,
        group: i32,
    }
    unsafe {
        let mut pt = POINT { x, y };
        let _ = ScreenToClient(lv, &mut pt);
        let mut pid = 0u32;
        GetWindowThreadProcessId(lv, Some(&mut pid));
        let Ok(proc) = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE, false, pid) else { return false };
        let size = std::mem::size_of::<HitInfo>();
        let mem = VirtualAllocEx(proc, None, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        let mut hit = false;
        if !mem.is_null() {
            let info = HitInfo { pt, flags: 0, item: -1, sub: 0, group: 0 };
            if WriteProcessMemory(proc, mem, &info as *const _ as *const c_void, size, None).is_ok() {
                const LVM_HITTEST: u32 = 0x1012;
                let mut res = 0usize;
                let ok = SendMessageTimeoutW(lv, LVM_HITTEST, WPARAM(0), LPARAM(mem as isize), SMTO_ABORTIFHUNG, 200, Some(&mut res));
                hit = ok.0 != 0 && (res as isize) >= 0;
            }
            let _ = VirtualFreeEx(proc, mem, 0, MEM_RELEASE);
        }
        let _ = CloseHandle(proc);
        hit
    }
}

/// Éléments sélectionnés sur le bureau (par l'API du shell, comme l'Explorateur).
fn desktop_selection() -> Vec<PathBuf> {
    use windows::core::{Interface, VARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, IServiceProvider, CLSCTX_ALL};
    let get = || -> windows::core::Result<Vec<PathBuf>> {
        unsafe {
            let sw: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
            let loc = VARIANT::from(0i32); // CSIDL_DESKTOP
            let root = VARIANT::default();
            let mut h = 0i32;
            let disp = sw.FindWindowSW(&loc, &root, SWC_DESKTOP, &mut h, SWFO_NEEDDISPATCH)?;
            let sp: IServiceProvider = disp.cast()?;
            let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
            let view = browser.QueryActiveShellView()?;
            let fv: IFolderView2 = view.cast()?;
            let arr = fv.GetSelection(false)?;
            let mut out = Vec::new();
            for i in 0..arr.GetCount()? {
                let item = arr.GetItemAt(i)?;
                if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    let s = p.to_string().unwrap_or_default();
                    windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const c_void));
                    if !s.is_empty() {
                        out.push(PathBuf::from(s));
                    }
                }
            }
            Ok(out)
        }
    };
    get().unwrap_or_default()
}

thread_local! {
    /// Point où le bouton gauche a été enfoncé sur le bureau vide.
    static DRAW_START: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) };
}

/// Bouton gauche enfoncé quelque part.
pub fn desktop_down(x: i32, y: i32) {
    let start = config::get().enclos_dessiner
        && on_desktop(x, y).is_some_and(|h| class_of(h) != "SysListView32" || !icon_at(h, x, y));
    DRAW_START.with(|c| c.set(start.then_some((x, y))));
}

/// Bouton gauche relâché : si un rectangle a été dessiné sur le bureau vide,
/// on propose d'y créer un enclos.
pub fn desktop_up(x: i32, y: i32) {
    let Some((x0, y0)) = DRAW_START.with(|c| c.take()) else { return };
    let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
    let s = unsafe { GetDpiForWindow(main).max(96) as f32 / 96.0 };
    let r = [x0.min(x), y0.min(y), (x - x0).abs(), (y - y0).abs()];
    if (r[2] as f32) < 90.0 * s || (r[3] as f32) < 60.0 * s {
        return;
    }
    let desk = stash::desktop_dir();
    let sel: Vec<PathBuf> = desktop_selection().into_iter().filter(|p| p.parent() == Some(desk.as_path())).collect();
    let with_sel = format!("{} ({})", tr("Créer un enclos avec la sélection", "Create a pen with the selection"), sel.len());
    let mut e = vec![Entry::Item(1, tr("Créer un enclos ici", "Create a pen here"), false)];
    if !sel.is_empty() {
        e.push(Entry::Item(2, &with_sel, false));
    }
    e.push(Entry::Item(3, tr("Créer un enclos dossier ici…", "Create a folder pen here…"), false));
    e.push(Entry::Sep);
    e.push(Entry::Sub(tr("Créer un widget ici", "Create a widget here"), crate::widgets::menu_sortes(10)));
    e.push(Entry::Sep);
    e.push(Entry::Item(4, tr("Annuler", "Cancel"), false));
    match show_menu(main, &e) {
        1 => create_at(None, Some(r), &[]),
        2 => create_at(None, Some(r), &sel),
        3 => {
            if let Some(p) = stash::pick_folder(main, tr("Dossier à afficher dans l'enclos", "Folder to show in the pen")) {
                create_at(Some(p), Some(r), &[]);
            }
        }
        n @ 10..=19 => crate::widgets::create_at((n - 10) as usize, Some(r)),
        _ => {}
    }
}

/// Double-clic quelque part : si c'était sur le bureau vide, on cache ou montre tout.
pub fn desktop_dblclick(x: i32, y: i32) {
    if !config::get().enclos_double_clic {
        return;
    }
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        if h.is_invalid() {
            return;
        }
        let root = GetAncestor(h, GA_ROOT);
        let rc = class_of(root);
        if rc != "Progman" && rc != "WorkerW" {
            return;
        }
        // Sur la liste d'icônes : seulement si aucun élément n'est sélectionné,
        // c'est-à-dire si le double-clic n'était pas sur une icône.
        if class_of(h) == "SysListView32" {
            const LVM_GETSELECTEDCOUNT: u32 = 0x1032;
            if SendMessageW(h, LVM_GETSELECTEDCOUNT, WPARAM(0), LPARAM(0)).0 != 0 {
                return;
            }
        }
    }
    toggle_hidden();
}

pub fn toggle_hidden() {
    devant::quitter();
    let Some((hidden, hwnds)) = with(|st| {
        st.hidden = !st.hidden;
        (st.hidden, st.enclos.iter().map(|f| f.hwnd).collect::<Vec<_>>())
    }) else {
        return;
    };
    for h in hwnds {
        unsafe {
            let _ = ShowWindow(h, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
    }
    if config::get().enclos_cacher_icones || !hidden {
        show_desktop_icons(!hidden);
    }
}

/// La liste d'icônes du bureau (SysListView32 sous SHELLDLL_DefView).
pub(crate) fn desktop_listview() -> Option<HWND> {
    unsafe {
        let find_in = |parent: HWND| -> Option<HWND> {
            let view = FindWindowExW(parent, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null()).ok()?;
            FindWindowExW(view, HWND::default(), w!("SysListView32"), PCWSTR::null()).ok()
        };
        if let Ok(p) = FindWindowW(w!("Progman"), PCWSTR::null()) {
            if let Some(lv) = find_in(p) {
                return Some(lv);
            }
        }
        // Après un changement de fond d'écran, la vue peut vivre dans un WorkerW.
        let mut found = HWND::default();
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
            let out = &mut *(lp.0 as *mut HWND);
            if let Ok(view) = FindWindowExW(h, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null()) {
                if let Ok(lv) = FindWindowExW(view, HWND::default(), w!("SysListView32"), PCWSTR::null()) {
                    *out = lv;
                    return FALSE;
                }
            }
            TRUE
        }
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut HWND as isize));
        (!found.is_invalid()).then_some(found)
    }
}

pub(crate) fn show_desktop_icons(show: bool) {
    if let Some(lv) = desktop_listview() {
        unsafe {
            let _ = ShowWindow(lv, if show { SW_SHOW } else { SW_HIDE });
        }
    }
}

// ---------------------------------------------------------------------------
// Menus

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) enum Entry<'a> {
    Item(u32, &'a str, bool),
    /// Élément grisé (titre de section, commande indisponible).
    Off(&'a str),
    Sep,
    Sub(&'a str, Vec<Entry<'a>>),
}

unsafe fn build(m: HMENU, entries: &[Entry]) {
    for e in entries {
        match e {
            Entry::Item(id, label, checked) => {
                let wl = wide(label);
                let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(m, flags, *id as usize, PCWSTR(wl.as_ptr()));
            }
            Entry::Off(label) => {
                let wl = wide(label);
                let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, PCWSTR(wl.as_ptr()));
            }
            Entry::Sep => {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            }
            Entry::Sub(label, list) => {
                if let Ok(sub) = CreatePopupMenu() {
                    build(sub, list);
                    let wl = wide(label);
                    let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, PCWSTR(wl.as_ptr()));
                }
            }
        }
    }
}

/// Comme `show_menu`, mais à ce point de l'écran et avec cet alignement : le dock s'en sert pour
/// ouvrir le menu à côté de l'icône agrandie par la loupe.
pub(crate) fn show_menu_en(hwnd: HWND, entries: &[Entry], (pt, alignement): (POINT, TRACK_POPUP_MENU_FLAGS)) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        build(m, entries);
        let _ = SetForegroundWindow(hwnd);
        let cmd = crate::menu::suivre(m, alignement, pt, hwnd);
        let _ = DestroyMenu(m);
        cmd
    }
}

pub(crate) fn show_menu(hwnd: HWND, entries: &[Entry]) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        build(m, entries);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = crate::menu::suivre(m, TPM_LEFTALIGN, pt, hwnd);
        let _ = DestroyMenu(m);
        cmd
    }
}

fn enclos_menu(hwnd: HWND) {
    let Some(data) = with_enclos(hwnd, |f, _| f.data.clone()) else { return };
    let (vue, onglets) = (data.vue(), !data.onglets.is_empty());
    let teintes: Vec<Entry> = COULEURS.iter().enumerate().map(|(i, t)| Entry::Item(100 + i as u32, t.nom(), *t == data.teinte)).collect();
    let regles: Vec<Entry> = REGLES.iter().enumerate().map(|(i, r)| Entry::Item(200 + i as u32, r.label(), *r == vue.regle)).collect();
    let mut e = vec![
        Entry::Item(1, tr("Renommer", "Rename"), false),
        Entry::Item(2, if data.replie { tr("Déplier", "Unroll") } else { tr("Replier", "Roll up") }, false),
    ];
    if data.is_group() {
        e.push(Entry::Sub(tr("Règle de tri", "Sorting rule"), regles));
    } else {
        e.push(Entry::Item(3, tr("Changer de dossier…", "Change folder…"), false));
    }
    e.push(Entry::Item(4, tr("Ouvrir dans l'Explorateur", "Open in File Explorer"), false));
    e.push(Entry::Sep);
    e.push(Entry::Sub(tr("Couleur", "Color"), teintes));
    e.push(Entry::Sub(tr("Barre de titre", "Title bar"), menu_titre(&data)));
    e.push(Entry::Item(11, tr("Onglets", "Tabs"), onglets));
    e.push(Entry::Item(10, tr("Verrouiller", "Lock"), data.verrouille));
    e.push(Entry::Sep);
    e.push(Entry::Item(5, tr("Nouvel enclos", "New pen"), false));
    e.push(Entry::Item(6, tr("Nouvel enclos dossier…", "New folder pen…"), false));
    e.push(Entry::Item(7, tr("Ranger le bureau", "Tidy the desktop"), false));
    e.push(Entry::Item(8, tr("Réglages des enclos…", "Pen settings…"), false));
    e.push(Entry::Sep);
    e.push(Entry::Item(9, tr("Supprimer l'enclos", "Delete the pen"), false));

    let cmd = show_menu(hwnd, &e);
    match cmd {
        1 if onglets => onglets::renommer(hwnd, usize::MAX),
        1 => start_rename(hwnd),
        2 => toggle_roll(hwnd),
        10 => toggle_lock(hwnd),
        3 => {
            if let Some(p) = stash::pick_folder(hwnd, tr("Dossier à afficher dans l'enclos", "Folder to show in the pen")) {
                with_enclos(hwnd, |f, _| {
                    f.data.changer_vue(|v| v.dossier = Some(p));
                    f.listing.clear();
                });
                refresh(hwnd);
                save();
            }
        }
        4 => stash::open(&data.dir()),
        5 => create(None),
        6 => command(CMD_NEW_FOLDER),
        7 => tidy_desktop(false),
        8 => reglages::open_tab(reglages::onglet::ENCLOS),
        9 => delete(hwnd, &data),
        11 if onglets => onglets::desactiver(hwnd),
        11 => onglets::activer(hwnd),
        100..=199 => {
            if let Some(t) = COULEURS.get((cmd - 100) as usize) {
                with_enclos(hwnd, |f, _| f.data.teinte = *t);
                save();
                unsafe { apply_effect(hwnd) };
            }
        }
        300..=399 => changer_titre(hwnd, cmd, data),
        200..=299 => {
            if let Some(r) = REGLES.get((cmd - 200) as usize) {
                with_enclos(hwnd, |f, _| f.data.changer_vue(|v| v.regle = *r));
                save();
            }
        }
        _ => {}
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// Sous-menu « Barre de titre » : le style de cet enclos seulement.
fn menu_titre(data: &EnclosData) -> Vec<Entry<'static>> {
    let t = &data.titre;
    let mut e = vec![
        Entry::Item(300, tr("Police et taille…", "Font and size…"), false),
        Entry::Item(301, tr("Gras", "Bold"), t.gras),
        Entry::Item(302, tr("Italique", "Italic"), t.italique),
        Entry::Item(303, tr("Souligné", "Underline"), t.souligne),
        Entry::Sep,
        Entry::Item(304, tr("À gauche", "Left"), t.cote == Cote::Gauche),
        Entry::Item(305, tr("Au centre", "Center"), t.cote == Cote::Centre),
        Entry::Item(306, tr("À droite", "Right"), t.cote == Cote::Droite),
        Entry::Sep,
        Entry::Item(307, tr("Masquer la barre de titre", "Hide the title bar"), data.titre_masque()),
    ];
    if data.titre_masque() {
        e.push(Entry::Item(308, tr("La montrer au passage de la souris", "Show it when the mouse passes over"), data.titre_survol()));
    }
    e.push(Entry::Sep);
    e.push(Entry::Item(309, tr("Revenir au style par défaut", "Back to the default style"), false));
    e
}

/// Commande du sous-menu « Barre de titre ».
fn changer_titre(hwnd: HWND, cmd: u32, data: EnclosData) {
    let mut t = data.titre.clone();
    match cmd {
        300 => {
            if !t.choisir(hwnd) {
                return;
            }
        }
        301 => t.gras = !t.gras,
        302 => t.italique = !t.italique,
        303 => t.souligne = !t.souligne,
        304 => t.cote = Cote::Gauche,
        305 => t.cote = Cote::Centre,
        306 => t.cote = Cote::Droite,
        307 => t.masque = Some(!data.titre_masque()),
        308 => t.survol = Some(!data.titre_survol()),
        309 => t = Style::default(),
        _ => return,
    }
    with_enclos(hwnd, |f, _| f.data.titre = t);
    save();
    unsafe {
        // Replié, l'enclos a la hauteur de son titre ; et la barre a pu apparaître ou se cacher.
        set_height(hwnd, false);
        SetTimer(hwnd, ANIM_TIMER, 8, None);
    }
}

fn item_menu(hwnd: HWND, idx: usize) {
    let Some((path, group)) = with_enclos(hwnd, |f, _| f.items.get(idx).map(|it| (it.path.clone(), f.data.is_group()))).flatten() else { return };
    // Le menu de Windows pour ce fichier, puis nos commandes.
    let mut e = vec![(2, tr("Afficher dans l'Explorateur", "Show in File Explorer"))];
    if group {
        e.push((3, tr("Remettre sur le bureau", "Put back on the desktop")));
    }
    e.push((4, tr("Options de l'enclos…", "Pen options…")));
    match menu_shell::montrer(&path, &e, true) {
        Choix::Windows => refresh_all(), // supprimé, coupé... (sinon vu dans les 2 secondes)
        Choix::Renommer => renommer_element(hwnd, &path),
        Choix::Notre(2) => stash::reveal(&path),
        Choix::Notre(3) => {
            stash::move_to(hwnd, &[path], &stash::desktop_dir());
            refresh_all();
        }
        Choix::Notre(4) => enclos_menu(hwnd),
        _ => {}
    }
}

fn delete(hwnd: HWND, data: &EnclosData) {
    let contenus = data.contenus();
    let msg = if onglets::nombre_de_fichiers(&contenus) > 0 {
        format!(
            "{} « {} » ?\n\n{}",
            tr("Supprimer l'enclos", "Delete the pen"),
            data.nom,
            tr("Ses fichiers retournent sur le bureau.", "Its files go back to the desktop.")
        )
    } else if contenus.iter().all(|o| o.is_group()) {
        format!("{} « {} » ?", tr("Supprimer l'enclos", "Delete the pen"), data.nom)
    } else {
        format!("{} « {} » ?\n\n{}", tr("Supprimer l'enclos", "Delete the pen"), data.nom, tr("Le dossier lui-même n'est pas touché.", "The folder itself is not touched."))
    };
    let (m, t) = (wide(&msg), wide("Ferrisdesk"));
    unsafe {
        if MessageBoxW(hwnd, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
    }
    if !onglets::vider(hwnd, &contenus, &stash::desktop_dir()) {
        refresh_all();
        return; // Déplacement annulé : on garde l'enclos.
    }
    with(|st| {
        st.enclos.retain(|f| f.hwnd != hwnd);
        save_state(st);
    });
    unsafe {
        glisser::refuser(hwnd);
        let _ = DestroyWindow(hwnd);
    }
}

fn toggle_roll(hwnd: HWND) {
    with_enclos(hwnd, |f, _| {
        f.data.replie = !f.data.replie;
        f.peek = false;
        f.scroll_target = 0.0;
    });
    save();
    unsafe { set_height(hwnd, true) };
}

fn toggle_lock(hwnd: HWND) {
    with_enclos(hwnd, |f, _| f.data.verrouille = !f.data.verrouille);
    save();
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

// ---------------------------------------------------------------------------
// Renommage (une petite zone de texte sur le titre)

fn start_rename(hwnd: HWND) {
    let Some((nom, scale, title_h, style)) = with_enclos(hwnd, |f, _| (f.data.nom.clone(), f.scale, f.data.barre(f.scale), f.data.titre.clone())) else { return };
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let pad = (6.0 * scale) as i32;
        let cadre = RECT { left: pad * 2, top: pad, right: rc.right - pad * 2, bottom: title_h as i32 - pad };
        ouvrir_saisie(hwnd, &wide(&nom), cadre, scale, -1, &style);
    }
}

/// Nom affiché d'un fichier (les raccourcis sans leur extension) et l'extension cachée.
fn nom_affiche(chemin: &Path) -> (String, &'static str) {
    let nom = chemin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for ext in [".lnk", ".url"] {
        if let Some(n) = nom.strip_suffix(ext) {
            return (n.to_string(), ext);
        }
    }
    (nom, "")
}

/// Renomme un fichier ou un dossier. Jamais par-dessus un autre ; changer seulement les
/// majuscules est permis.
fn renommer_fichier(ancien: &Path, nom: &str) -> bool {
    let (avant, ext) = nom_affiche(ancien);
    let nouveau = ancien.with_file_name(format!("{nom}{ext}"));
    let permis = !nom.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']);
    permis && (!nouveau.exists() || nom.to_lowercase() == avant.to_lowercase()) && std::fs::rename(ancien, &nouveau).is_ok()
}

/// Ouvre la saisie d'un nouveau nom, directement sous l'icône de l'élément.
fn renommer_element(hwnd: HWND, chemin: &Path) {
    let place = with_enclos(hwnd, |f, _| {
        let i = f.items.iter().position(|it| it.path == *chemin)?;
        let (cells, _) = f.cells();
        let (cx, cy) = *cells.get(i)?;
        f.renomme = Some(chemin.to_path_buf());
        Some((f.scale, cx, cy - f.scroll))
    });
    let Some((scale, cx, cy)) = place.flatten() else { return };
    let (_, cell, icone) = sizes(scale);
    let (nom, _) = nom_affiche(chemin);
    // Comme Windows : l'extension d'un fichier n'est pas sélectionnée.
    let fin = match nom.rfind('.') {
        Some(p) if p > 0 && !chemin.is_dir() => nom[..p].encode_utf16().count() as isize,
        _ => -1,
    };
    let haut = (cy + icone + 10.0 * scale) as i32;
    let cadre = RECT { left: cx as i32, top: haut, right: (cx + cell) as i32, bottom: haut + (20.0 * scale) as i32 };
    ouvrir_saisie(hwnd, &wide(&nom), cadre, scale, fin, &Style::default());
}

/// Champ de saisie dans l'enclos. `fin` : fin de la partie sélectionnée (-1 : tout).
fn ouvrir_saisie(hwnd: HWND, text: &[u16], cadre: RECT, scale: f32, fin: isize, style: &Style) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cote = match style.cote {
            Cote::Gauche => ES_LEFT,
            Cote::Centre => ES_CENTER,
            Cote::Droite => ES_RIGHT,
        };
        let police = style.police_gdi(scale);
        let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | cote as u32 | ES_AUTOHSCROLL as u32);
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(text.as_ptr()),
            style,
            cadre.left,
            cadre.top,
            cadre.right - cadre.left,
            cadre.bottom - cadre.top,
            hwnd,
            HMENU::default(),
            hinst,
            None,
        ) else {
            return;
        };
        SendMessageW(edit, WM_SETFONT, WPARAM(police.0 as usize), LPARAM(1));
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        with_enclos(hwnd, |f, _| f.edit = edit);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(edit);
        const EM_SETSEL: u32 = 0x00B1;
        SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(fin));
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let parent = GetParent(hwnd).unwrap_or_default();
    match msg {
        WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => {
            let _ = PostMessageW(parent, WM_RENAME_DONE, WPARAM(1), LPARAM(0));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            let _ = PostMessageW(parent, WM_RENAME_DONE, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        // Pas de « bip » à l'appui sur Entrée ou Échap.
        WM_CHAR if wp.0 == 13 || wp.0 == 27 => LRESULT(0),
        WM_KILLFOCUS => {
            let _ = PostMessageW(parent, WM_RENAME_DONE, WPARAM(1), LPARAM(0));
            DefSubclassProc(hwnd, msg, wp, lp)
        }
        _ => DefSubclassProc(hwnd, msg, wp, lp),
    }
}

fn finish_rename(hwnd: HWND, keep: bool) {
    let Some((edit, element, onglet)) = with_enclos(hwnd, |f, _| {
        if f.edit.is_invalid() {
            return (HWND::default(), None, None);
        }
        (std::mem::take(&mut f.edit), f.renomme.take(), f.bande.renomme.take())
    }) else {
        return;
    };
    if edit.is_invalid() {
        return;
    }
    let mut refuse = false;
    unsafe {
        if keep {
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(edit, &mut buf);
            let name = String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string();
            if let Some(ancien) = &element {
                refuse = !name.is_empty() && name != nom_affiche(ancien).0 && !renommer_fichier(ancien, &name);
            } else if let Some(id) = onglet {
                onglets::nommer(hwnd, id, &name);
            } else {
                // Un nom vide est permis : l'enclos n'a alors pas de titre.
                with_enclos(hwnd, |f, _| f.data.nom = name.clone());
                let t = wide(&name);
                let _ = SetWindowTextW(hwnd, PCWSTR(t.as_ptr()));
                save();
            }
        }
        let _ = RemoveWindowSubclass(edit, Some(edit_proc), 1);
        let _ = DestroyWindow(edit);
        let _ = InvalidateRect(hwnd, None, false);
        if element.is_some() {
            refresh_all();
        }
        if refuse {
            let m = wide(tr("Ce nom n'est pas possible : il est déjà pris, interdit par Windows, ou le fichier est ouvert.", "This name can't be used: it is already taken, not allowed by Windows, or the file is open."));
            MessageBoxW(hwnd, PCWSTR(m.as_ptr()), w!("Ferrisdesk"), MB_OK | MB_ICONWARNING);
        }
    }
}

// ---------------------------------------------------------------------------
// Aimantation : bords de l'écran et des autres enclos

fn snap_targets(hwnd: HWND) -> (Vec<i32>, Vec<i32>, i32) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let w = mi.rcWork;
        let gap = (10.0 * GetDpiForWindow(hwnd).max(96) as f32 / 96.0) as i32;
        xs.extend([w.left + gap, w.right - gap]);
        ys.extend([w.top + gap, w.bottom - gap]);
        let mut others: Vec<HWND> = with(|st| st.enclos.iter().map(|f| f.hwnd).filter(|h| *h != hwnd).collect()).unwrap_or_default();
        // Les widgets s'aimantent aussi aux enclos, et inversement.
        others.extend(crate::widgets::hwnds().into_iter().filter(|h| *h != hwnd));
        for o in others {
            let mut r = RECT::default();
            if GetWindowRect(o, &mut r).is_ok() && IsWindowVisible(o).as_bool() {
                xs.extend([r.left, r.right, r.left - gap, r.right + gap]);
                ys.extend([r.top, r.bottom, r.top - gap, r.bottom + gap]);
            }
        }
        (xs, ys, gap + 4)
    }
}

fn nearest(v: i32, targets: &[i32], range: i32) -> Option<i32> {
    targets.iter().map(|t| t - v).filter(|d| d.abs() <= range).min_by_key(|d| d.abs())
}

pub(crate) unsafe fn snap_move(hwnd: HWND, r: &mut RECT) {
    let (xs, ys, range) = snap_targets(hwnd);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let dx = nearest(r.left, &xs, range).or_else(|| nearest(r.right, &xs, range)).unwrap_or(0);
    let dy = nearest(r.top, &ys, range).or_else(|| nearest(r.bottom, &ys, range)).unwrap_or(0);
    r.left += dx;
    r.top += dy;
    r.right = r.left + w;
    r.bottom = r.top + h;
}

pub(crate) unsafe fn snap_size(hwnd: HWND, edge: u32, r: &mut RECT) {
    let (xs, ys, range) = snap_targets(hwnd);
    if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
        r.left += nearest(r.left, &xs, range).unwrap_or(0);
    }
    if matches!(edge, WMSZ_RIGHT | WMSZ_TOPRIGHT | WMSZ_BOTTOMRIGHT) {
        r.right += nearest(r.right, &xs, range).unwrap_or(0);
    }
    if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        r.top += nearest(r.top, &ys, range).unwrap_or(0);
    }
    if matches!(edge, WMSZ_BOTTOM | WMSZ_BOTTOMLEFT | WMSZ_BOTTOMRIGHT) {
        r.bottom += nearest(r.bottom, &ys, range).unwrap_or(0);
    }
}

/// Retient la place de l'enclos (pour la résolution actuelle) après un déplacement.
fn remember_place(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        with_enclos(hwnd, |f, _| {
            let key = res_key();
            let old_h = place_for(&f.data).map(|p| p[3]).unwrap_or(r.bottom - r.top);
            // Repliée, la fenêtre n'a que la hauteur du titre : on garde la vraie hauteur.
            let h = if f.rolled() { old_h } else { r.bottom - r.top };
            f.data.places.insert(key, [r.left, r.top, r.right - r.left, h]);
        });
    }
    save();
    reclip();
}

// ---------------------------------------------------------------------------
// Fenêtre

fn client_pt(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

fn cursor_inside(hwnd: HWND) -> bool {
    unsafe {
        let mut pt = POINT::default();
        let mut r = RECT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = GetWindowRect(hwnd, &mut r);
        pt.x >= r.left - 4 && pt.x < r.right + 4 && pt.y >= r.top - 4 && pt.y < r.bottom + 4
    }
}

/// La souris arrive sur l'enclos : sa barre de titre peut réapparaître.
fn hover_enter(hwnd: HWND) {
    let first = with_enclos(hwnd, |f, _| !std::mem::replace(&mut f.hover_in, true)).unwrap_or(false);
    if first {
        unsafe {
            SetTimer(hwnd, HOVER_TIMER, 200, None);
            SetTimer(hwnd, ANIM_TIMER, 8, None);
        }
    }
}

/// Déplie un enclos replié tant que la souris est dessus.
fn start_peek(hwnd: HWND) {
    if !config::get().enclos_survol {
        return;
    }
    let go = with_enclos(hwnd, |f, _| {
        if f.data.replie && !f.peek {
            f.peek = true;
            true
        } else {
            false
        }
    });
    if go == Some(true) {
        unsafe {
            set_height(hwnd, true);
            SetTimer(hwnd, PEEK_TIMER, 250, None);
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Pas de cadre Windows : toute la fenêtre est à nous.
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_NCHITTEST => {
                let (sx, sy) = client_pt(lp);
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                let Some((scale, rolled, is_locked, title_h)) = with_enclos(hwnd, |f, _| (f.scale, f.rolled(), locked(f), f.title_h().max(f.drag_strip()))) else {
                    return LRESULT(HTCLIENT as isize);
                };
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                if with_enclos(hwnd, |f, _| button_at(f, pt.x, pt.y) != 0 || f.onglet_a(pt.x, pt.y).is_some()) == Some(true) {
                    return LRESULT(HTCLIENT as isize);
                }
                // Verrouillée : ni déplacement ni redimensionnement.
                if is_locked {
                    return LRESULT(HTCLIENT as isize);
                }
                let b = (6.0 * scale) as i32;
                let (x, y) = (sx - r.left, sy - r.top);
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let (l, rt, t, bt) = (x < b, x >= w - b, y < b, y >= h - b && !rolled);
                let ht = match (l, rt, t, bt) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT,
                    (_, true, ..) => HTRIGHT,
                    (_, _, _, true) => HTBOTTOM,
                    _ if y < title_h as i32 => HTCAPTION,
                    _ => HTCLIENT,
                };
                LRESULT(ht as isize)
            }
            WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTCAPTION => {
                toggle_roll(hwnd);
                LRESULT(0)
            }
            WM_NCRBUTTONUP if wp.0 as u32 == HTCAPTION => {
                enclos_menu(hwnd);
                LRESULT(0)
            }
            WM_NCMOUSEMOVE => {
                start_peek(hwnd);
                hover_enter(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            // Toujours dessinée comme active, pour garder le verre dépoli (voir apply_effect).
            // lparam = -1 : Windows ne redessine pas le cadre (évite un liseré blanc).
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)),
            WM_NCPAINT => LRESULT(0),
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
                mm.ptMinTrackSize = POINT { x: (76.0 * s) as i32, y: (30.0 * s) as i32 };
                LRESULT(0)
            }
            WM_MOVING => {
                snap_move(hwnd, &mut *(lp.0 as *mut RECT));
                LRESULT(1)
            }
            WM_SIZING => {
                snap_size(hwnd, wp.0 as u32, &mut *(lp.0 as *mut RECT));
                LRESULT(1)
            }
            WM_EXITSIZEMOVE => {
                remember_place(hwnd);
                LRESULT(0)
            }
            // Reste posée sur le bureau, sous les fenêtres.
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
                let editing = with_enclos(hwnd, |f, _| !f.edit.is_invalid()).unwrap_or(false);
                LRESULT(if editing { MA_ACTIVATE } else { MA_NOACTIVATE } as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_enclos(hwnd, |f, text| f.paint(text));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                with_enclos(hwnd, |f, _| f.scale = (wp.0 & 0xFFFF) as f32 / 96.0);
                let _ = SetWindowPos(hwnd, HWND::default(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = client_pt(lp);
                start_peek(hwnd);
                hover_enter(hwnd);
                // Glisser un élément hors de l'enclos : vrai glisser-déposer Windows.
                let drag = with_enclos(hwnd, |f, _| {
                    let (i, sx, sy) = f.press?;
                    if (wp.0 & 0x0001) == 0 {
                        f.press = None;
                        return None;
                    }
                    if (x - sx).abs() + (y - sy).abs() > 6 {
                        f.press = None;
                        return f.items.get(i).map(|it| it.path.clone());
                    }
                    None
                })
                .flatten();
                if let Some(p) = drag {
                    devant::pendant_glisser(|| {
                        stash::drag_out(hwnd, &[p]);
                    });
                    refresh_all();
                    return LRESULT(0);
                }
                let changed = with_enclos(hwnd, |f, _| {
                    let h = f.item_at(x, y);
                    let b = button_at(f, x, y);
                    let o = f.onglet_a(x, y);
                    let c = h != f.hover || b != f.btn_hover || o != f.bande.survol;
                    f.bande.survol = o;
                    f.hover = h;
                    f.btn_hover = b;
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
                with_enclos(hwnd, |f, _| {
                    f.hover = None;
                    f.btn_hover = 0;
                    f.bande.survol = None;
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == PEEK_TIMER => {
                let busy = with_enclos(hwnd, |f, _| f.anim.is_some()).unwrap_or(false);
                if !busy && !cursor_inside(hwnd) && GetCapture() != hwnd {
                    let _ = KillTimer(hwnd, PEEK_TIMER);
                    with_enclos(hwnd, |f, _| f.peek = false);
                    set_height(hwnd, true);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == HOVER_TIMER => {
                if !cursor_inside(hwnd) && GetCapture() != hwnd {
                    let _ = KillTimer(hwnd, HOVER_TIMER);
                    with_enclos(hwnd, |f, _| f.hover_in = false);
                    SetTimer(hwnd, ANIM_TIMER, 8, None);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == ANIM_TIMER => {
                if !anim_step(hwnd) {
                    let _ = KillTimer(hwnd, ANIM_TIMER);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if with_enclos(hwnd, |f, _| button_at(f, client_pt(lp).0, client_pt(lp).1)).unwrap_or(0) != 0 => {
                let (x, y) = client_pt(lp);
                with_enclos(hwnd, |f, _| f.btn_press = button_at(f, x, y));
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if with_enclos(hwnd, |f, _| f.onglet_a(client_pt(lp).0, client_pt(lp).1).is_some()) == Some(true) => {
                let (x, y) = client_pt(lp);
                match with_enclos(hwnd, |f, _| f.onglet_a(x, y)).flatten() {
                    Some(n) if msg == WM_LBUTTONDBLCLK => onglets::renommer(hwnd, n),
                    Some(n) => onglets::choisir(hwnd, n),
                    None => {}
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = client_pt(lp);
                with_enclos(hwnd, |f, _| f.press = f.item_at(x, y).map(|i| (i, x, y)));
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = client_pt(lp);
                let clicked = with_enclos(hwnd, |f, _| {
                    f.press = None;
                    let b = std::mem::take(&mut f.btn_press);
                    if b != 0 && button_at(f, x, y) == b {
                        b
                    } else {
                        0
                    }
                })
                .unwrap_or(0);
                match clicked {
                    1 => toggle_roll(hwnd),
                    2 => toggle_lock(hwnd),
                    3 => onglets::menu_plus(hwnd),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = client_pt(lp);
                // Enclos verrouillée : son titre n'est plus une poignée, on gère le double-clic ici.
                let in_title = with_enclos(hwnd, |f, _| (y as f32) < f.title_h()).unwrap_or(false);
                if in_title {
                    toggle_roll(hwnd);
                    return LRESULT(0);
                }
                let p = with_enclos(hwnd, |f, _| f.item_at(x, y).and_then(|i| f.items.get(i)).map(|it| it.path.clone())).flatten();
                if let Some(p) = p {
                    devant::quitter();
                    stash::open(&p);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = client_pt(lp);
                match with_enclos(hwnd, |f, _| (f.onglet_a(x, y), f.item_at(x, y))).unwrap_or_default() {
                    (Some(n), _) => onglets::menu_onglet(hwnd, n),
                    (_, Some(i)) => item_menu(hwnd, i),
                    _ => enclos_menu(hwnd),
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
                let mut p = POINT { x: client_pt(lp).0, y: client_pt(lp).1 };
                let _ = ScreenToClient(hwnd, &mut p);
                if with_enclos(hwnd, |f, _| f.onglet_a(p.x, p.y).is_some()) == Some(true) {
                    onglets::voisin(hwnd, delta > 0.0);
                    return LRESULT(0);
                }
                with_enclos(hwnd, |f, _| {
                    let (_, cell, _) = sizes(f.scale);
                    f.scroll_target = (f.scroll_target - delta / 120.0 * cell * 0.9).clamp(0.0, f.max_scroll());
                });
                SetTimer(hwnd, ANIM_TIMER, 8, None);
                LRESULT(0)
            }
            // Fichiers lâchés sur l'enclos : ils y sont rangés.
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
                let mut p = POINT::default();
                let _ = DragQueryPoint(hdrop, &mut p);
                DragFinish(hdrop);
                if let Some(dir) = onglets::dossier_a(hwnd, p) {
                    paths.retain(|p| p.parent() != Some(dir.as_path()) && *p != dir);
                    if !paths.is_empty() {
                        stash::move_to(hwnd, &paths, &dir);
                    }
                }
                refresh_all();
                LRESULT(0)
            }
            WM_RENAME_DONE => {
                finish_rename(hwnd, wp.0 == 1);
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

/// Un vrai enclos, pour les essais des autres modules (le bureau n'est pas touché).
#[cfg(test)]
pub(crate) fn essai_ouvrir(place: [i32; 4]) -> HWND {
    classe();
    ST.with(|s| *s.borrow_mut() = Some(State { enclos: Vec::new(), text: Text::new(), hidden: false, main: HWND::default(), seen: HashSet::new() }));
    create_at(Some(PathBuf::from(r"C:\Windows\Web")), Some(place), &[]);
    hwnds()[0]
}

#[cfg(test)]
pub(crate) fn essai_cacher(oui: bool) {
    with(|st| st.hidden = oui);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Un enclos fictif, dessiné hors écran (image du README).
    pub(crate) fn vitrine(nom: &str, items: Vec<stash::Item>, w: i32, h: i32, echelle: f32) -> Canvas {
        let mut e = unsafe { essai(Style { gras: true, ..Default::default() }, false, (w, h), HWND::default()) };
        e.data.nom = nom.into();
        e.items = items;
        e.scale = echelle;
        e.paint(&mut Text::new());
        e.canvas
    }

    /// Un enclos de test, sans l'enregistrer.
    pub(super) unsafe fn essai(style: Style, replie: bool, taille: (i32, i32), hwnd: HWND) -> Enclos {
        Enclos {
            data: EnclosData { nom: "Documents".into(), titre: style, replie, ..Default::default() },
            hwnd,
            scale: 1.0,
            listing: Vec::new(),
            items: Vec::new(),
            canvas: Canvas::new(taille.0, taille.1),
            surface: Surface::new(taille.0, taille.1),
            scroll: 0.0,
            hover: None,
            press: None,
            peek: false,
            edit: HWND::default(),
            renomme: None,
            anim: None,
            scroll_target: 0.0,
            btn_hover: 0,
            btn_press: 0,
            hover_in: false,
            title_t: 1.0,
            rendu: None,
            bande: Default::default(),
        }
    }

    /// Planche de barres de titre, dessinée hors écran :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_titres -- --ignored`
    #[test]
    #[ignore]
    fn rendu_titres() {
        let d = Style::default;
        let styles = [
            d(),
            Style { cote: Cote::Gauche, gras: true, ..d() },
            Style { cote: Cote::Droite, italique: true, ..d() },
            Style { souligne: true, police: "Georgia".into(), taille: 18.0, ..d() },
            Style { cote: Cote::Gauche, police: "Comic Sans MS".into(), taille: 28.0, gras: true, italique: true, souligne: true, ..d() },
            Style { cote: Cote::Droite, taille: 48.0, ..d() },
        ];
        let mut planche = Canvas::new(360, 430);
        let mut y0 = 4;
        for st in styles {
            let h = st.barre() as i32;
            let mut e = unsafe { essai(st, false, (340, h), HWND::default()) };
            e.draw_title(&mut Text::new(), [14, 14, 18], [250, 250, 252], 0.35, true);
            for y in 0..h {
                for x in 0..340 {
                    planche.blend_premul(x + 10, y + y0, e.canvas.px[(y * 340 + x) as usize], 1.0);
                }
            }
            y0 += h + 8;
        }
        crate::render::enregistrer(&planche, "titres");
    }

    /// Le vrai enclos, sauf qu'il reste devant les autres fenêtres.
    unsafe extern "system" fn proc_essai(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_WINDOWPOSCHANGING { DefWindowProcW(h, m, wp, lp) } else { proc_(h, m, wp, lp) }
    }

    unsafe extern "system" fn proc_fond(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            for i in 0..24 {
                let b = CreateSolidBrush(COLORREF([0x0030_90F0, 0x00C0_5020, 0x0040_B060][i % 3]));
                FillRect(dc, &RECT { left: i as i32 * 20, top: 0, right: i as i32 * 20 + 20, bottom: 400 }, b);
                let _ = DeleteObject(b);
            }
            let _ = EndPaint(h, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(h, m, wp, lp)
    }

    /// Les quatre effets, photographiés à l'écran devant des rayures (fenêtres visibles 4 s).
    /// LOCALAPPDATA doit désigner un dossier d'essai, pour ne pas toucher aux vrais réglages.
    #[test]
    #[ignore]
    fn rendu_effets() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            for (nom, p) in [(w!("EssaiEnclos"), proc_essai as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (w!("EssaiFond"), proc_fond)] {
                RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(p), hInstance: hinst, lpszClassName: nom, ..Default::default() });
            }
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let fond = CreateWindowExW(ex, w!("EssaiFond"), w!(""), WS_POPUP, 700, 350, 480, 240, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let h = CreateWindowExW(ex, w!("EssaiEnclos"), w!(""), WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN, 740, 380, 400, 180, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let mut e = essai(Style { cote: Cote::Gauche, gras: true, ..Default::default() }, false, (400, 180), h);
            e.items = [r"C:\Windows", r"C:\Windows\notepad.exe", r"C:\Windows\win.ini"].iter().map(|p| stash::load_item(p.into())).collect();
            ST.with(|s| *s.borrow_mut() = Some(State { enclos: vec![e], text: Text::new(), hidden: false, main: HWND::default(), seen: HashSet::new() }));
            for (nom, effet) in [("depoli", Effet::VerreDepoli), ("mica", Effet::Flou), ("opaque", Effet::Teinte), ("clair", Effet::VerreTransparent), ("depoli2", Effet::VerreDepoli), ("depoli_60", Effet::VerreDepoli), ("opaque_100", Effet::Teinte)] {
                let t = nom.split_once('_').map_or(0, |n| n.1.parse().unwrap());
                config::update(|c| (c.enclos_effet, c.enclos_transparence) = (effet, t));
                apply_effect(h);
                let _ = ShowWindow(fond, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(h, HWND_TOPMOST, 740, 380, 400, 180, SWP_NOACTIVATE | SWP_FRAMECHANGED);
                let _ = InvalidateRect(h, None, false);
                let t0 = std::time::Instant::now();
                while t0.elapsed().as_millis() < 750 {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let photo = Surface::new(480, 240);
                let ecran = GetDC(HWND::default());
                let _ = BitBlt(photo.dc, 0, 0, 480, 240, ecran, 700, 350, SRCCOPY);
                ReleaseDC(HWND::default(), ecran);
                let mut c = Canvas::new(480, 240);
                for (d, s) in c.px.iter_mut().zip(std::slice::from_raw_parts(photo.bits, 480 * 240)) {
                    *d = s | 0xFF00_0000;
                }
                crate::render::enregistrer(&c, nom);
            }
            let _ = DestroyWindow(h);
            let _ = DestroyWindow(fond);
        }
    }

    #[test]
    fn renommer_un_element() {
        let d = std::env::temp_dir().join(format!("ferrisdesk-renommer-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["a.txt", "b.txt", "Atlas.lnk"] {
            std::fs::write(d.join(n), n).unwrap();
        }
        assert_eq!(nom_affiche(&d.join("Atlas.lnk")), ("Atlas".to_string(), ".lnk"));
        // Un raccourci garde son extension cachée.
        assert!(renommer_fichier(&d.join("Atlas.lnk"), "Atlas 2"));
        assert!(d.join("Atlas 2.lnk").exists());
        // Jamais par-dessus un autre fichier, ni hors du dossier.
        assert!(!renommer_fichier(&d.join("a.txt"), "b.txt"));
        assert!(!renommer_fichier(&d.join("a.txt"), "..\\c.txt"));
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "b.txt");
        // Changer seulement les majuscules.
        assert!(renommer_fichier(&d.join("a.txt"), "A.txt"));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }
}
