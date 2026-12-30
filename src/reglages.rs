//! Fenêtre de réglages en verre dépoli (Acrylic de Windows 11), avec onglets.
//!
//! Les contrôles sont dessinés à la main dans un tampon BGRA, comme le rabat :
//! les zones laissées transparentes montrent le flou de Windows derrière.
//! Sous Windows 10 (pas d'Acrylic), le fond devient simplement opaque.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, BureauxCote, Coin, Config, Couleur, CouleurReserve, DockCote, DosRabat, Effet, IlotPosition, IlotStyle, Langue, TailleIcones, Theme, COULEURS};
use crate::enclos;
use crate::i18n::tr;
use crate::raccourcis::{self, Action, Touches};
use crate::render::{Canvas, Text};
use crate::magasin;
use crate::sauvegarde::{self, Sauvegarde};
use crate::{reprise, stash, Surface};

const WM_REDESSINER: u32 = WM_APP + 40;
/// Remettre les réglages par défaut, après confirmation.
const WM_REMETTRE: u32 = WM_APP + 41;
/// Sauvegarde des réglages (wparam : `SAUVER`, `RESTAURER` ou `REVENIR`).
const WM_SAUVEGARDE: u32 = WM_APP + 42;
/// Choisir un dossier à garder dans le dock.
const WM_DOSSIER_DOCK: u32 = WM_APP + 43;
const SAUVER: usize = 0;
const RESTAURER: usize = 1;
const REVENIR: usize = 2;

/// Les onglets, et leur ordre : le bureau d'abord, puis les bords de l'écran.
pub mod onglet {
    use crate::i18n::tr;

    pub const GENERAL: usize = 0;
    pub const RABAT: usize = 1;
    pub const ENCLOS: usize = 2;
    pub const WIDGETS: usize = 3;
    pub const ILOT: usize = 4;
    pub const DOCK: usize = 5;
    pub const PERF: usize = 6;
    pub const A_PROPOS: usize = 7;
    pub const RACCOURCIS: usize = 8;
    pub const APPLIS: usize = 9;
    pub const MOSAIQUE: usize = 10;
    pub const BUREAUX: usize = 11;
    pub const ORDRE: [usize; 12] = [GENERAL, RABAT, ENCLOS, WIDGETS, ILOT, DOCK, APPLIS, MOSAIQUE, BUREAUX, PERF, RACCOURCIS, A_PROPOS];

    pub fn nom(i: usize) -> &'static str {
        match i {
            GENERAL => tr("Général", "General"),
            RABAT => tr("Rabat", "Flap"),
            ENCLOS => tr("Enclos", "Pens"),
            WIDGETS => "Widgets",
            ILOT => tr("Îlot", "Island"),
            DOCK => "Dock",
            APPLIS => tr("Vue des applis", "App view"),
            MOSAIQUE => tr("Mosaïque", "Tiling"),
            BUREAUX => tr("Bureaux virtuels", "Virtual desktops"),
            PERF => tr("Performances", "Performance"),
            RACCOURCIS => tr("Raccourcis", "Shortcuts"),
            _ => tr("À propos", "About"),
        }
    }
}

/// Message envoyé à la fenêtre principale quand un réglage change.
pub const WM_CONFIG: u32 = WM_APP + 2;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static PENDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Fenêtre principale à prévenir des changements.
pub fn set_main(hwnd: HWND) {
    MAIN.store(hwnd.0 as isize, Ordering::Relaxed);
}

/// La fenêtre principale a traité le dernier changement.
pub fn config_handled() {
    PENDING.store(false, Ordering::Relaxed);
}

/// Un réglage a changé ailleurs qu'ici : la fenêtre principale l'applique.
pub fn prevenir() {
    notify_main();
}

fn notify_main() {
    // Un seul message en attente à la fois (un curseur qu'on fait glisser en envoie beaucoup).
    if !PENDING.swap(true, Ordering::Relaxed) {
        let h = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
        unsafe {
            let _ = PostMessageW(h, WM_CONFIG, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------
// Couleurs

struct Pal {
    dark: bool,
    text: [u8; 3],
    sub: [u8; 3],
    card: ([u8; 3], f32),
    card_hot: ([u8; 3], f32),
    track: ([u8; 3], f32),
    accent: [u8; 3],
    solid: [u8; 3],
}

fn system_light() -> bool {
    let mut v: u32 = 0;
    let mut sz = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut c_void),
            Some(&mut sz),
        )
    };
    r.is_ok() && v != 0
}

/// Couleur d'accent de Windows.
pub fn accent() -> [u8; 3] {
    let (mut c, mut opaque) = (0u32, BOOL(0));
    if unsafe { DwmGetColorizationColor(&mut c, &mut opaque) }.is_ok() {
        [(c >> 16) as u8, (c >> 8) as u8, c as u8]
    } else {
        [0, 120, 215]
    }
}

pub fn is_dark() -> bool {
    match config::get().theme {
        Theme::Sombre => true,
        Theme::Clair => false,
        Theme::Systeme => !system_light(),
    }
}

fn palette() -> Pal {
    let accent = accent();
    if is_dark() {
        Pal {
            dark: true,
            text: [242, 242, 247],
            sub: [170, 170, 182],
            card: ([255, 255, 255], 0.06),
            card_hot: ([255, 255, 255], 0.10),
            track: ([255, 255, 255], 0.20),
            accent,
            solid: [32, 32, 36],
        }
    } else {
        Pal {
            dark: false,
            text: [22, 22, 26],
            sub: [92, 92, 104],
            card: ([255, 255, 255], 0.55),
            card_hot: ([255, 255, 255], 0.78),
            track: ([0, 0, 0], 0.16),
            accent,
            solid: [243, 243, 246],
        }
    }
}

// ---------------------------------------------------------------------------
// État de la fenêtre

enum Act {
    Tab(usize),
    Set(Box<dyn Fn(&mut Config)>),
    Slider { min: u32, max: u32, set: fn(&mut Config, u32) },
    Autostart(bool),
    OpenStash,
    Reset,
    /// Enregistrer ou restaurer une sauvegarde (voir `WM_SAUVEGARDE`).
    Sauvegarde(usize),
    /// Commande d'enclos, exécutée par la fenêtre principale.
    Enclos(usize),
    /// Nouveau widget (0 horloge, 1 calendrier, 2 mémo), créé par la fenêtre principale.
    Widget(usize),
    /// Champ de texte de la ville (météo) : y écrire, chercher, choisir parmi les villes trouvées.
    City,
    ChercherVille,
    VilleChoix(crate::sysinfo::Ville),
    /// Mises à jour : chercher, installer, voir la page de la release.
    MajVerifier,
    MajInstaller,
    MajPage,
    MajStore,
    PageCapteurs,
    /// Choisir un dossier à garder dans le dock.
    DossierDock,
    /// Choisir les touches de cette action : on attend qu'elles soient enfoncées.
    Raccourci(Action),
    RaccourcisOrigine,
    /// Reprendre les applis de la barre des tâches dans le dock, ou y renoncer.
    Reprise,
    /// « C'est parti » : ferme la fenêtre d'accueil.
    AccueilFini,
}

struct Hit {
    r: (f32, f32, f32, f32),
    act: Act,
}

struct Ui {
    hwnd: HWND,
    scale: f32,
    glass: bool,
    canvas: Canvas,
    surface: Surface,
    text: Text,
    tab: usize,
    hits: Vec<Hit>,
    hover: Option<usize>,
    drag: Option<usize>,
    /// Défilement du contenu (onglets trop longs pour la fenêtre).
    scroll: f32,
    content_h: f32,
    /// Ville en train d'être tapée.
    saisie: Option<String>,
    /// Amener le champ de la ville à l'écran et y écrire (ouvert depuis l'îlot).
    viser_ville: bool,
    /// L'action dont on choisit les touches, et ce qu'il y a à en dire (touches déjà
    /// enfoncées, ou combinaison refusée).
    capture: Option<(Action, Saisie)>,
    /// Date de l'état d'avant la dernière restauration, s'il est encore là.
    retour: Option<String>,
    /// Ce que vient de faire la sauvegarde, affiché sous ses boutons.
    avis: Option<String>,
    /// Amener cet avis à l'écran.
    viser_avis: bool,
}

#[derive(Default)]
struct Saisie {
    debut: String,
    refus: Option<&'static str>,
}

const W: f32 = 820.0;
const H: f32 = 680.0;
const SIDE: f32 = 210.0;
/// Numéro d'« onglet » de la fenêtre d'accueil (premier lancement) : elle remplace tout.
const ACCUEIL: usize = 99;

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Redessine la fenêtre de réglages si elle est ouverte.
pub fn refresh() {
    if let Some(h) = with_ui(|u| u.hwnd) {
        unsafe {
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// Ouvre les réglages de l'îlot sur le champ de la ville, prêt à écrire.
pub fn ouvrir_ville() {
    open();
    with_ui(|u| u.viser_ville = true);
    open_tab(onglet::ILOT);
}

/// Ouvre les réglages directement sur un onglet.
pub fn open_tab(tab: usize) {
    open();
    if let Some(h) = with_ui(|u| {
        if u.tab != tab {
            (u.tab, u.scroll) = (tab, 0.0);
        }
        u.hwnd
    }) {
        unsafe {
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// Une sauvegarde vient d'être restaurée : on le dit là où on l'a demandé.
pub fn ouvrir_restaure() {
    open();
    with_ui(|u| (u.avis, u.viser_avis) = (Some(tr("C'est fait : la sauvegarde est restaurée.", "Done: the backup is restored.").into()), true));
    open_tab(onglet::GENERAL);
}

/// Premier lancement : la même fenêtre, avec les choix essentiels. Ils s'appliquent tout de
/// suite, comme dans les réglages : on voit ce qu'on choisit.
pub fn ouvrir_accueil() {
    open_tab(ACCUEIL);
    if let Some(h) = with_ui(|u| u.hwnd) {
        let t = wide(&format!("Ferrisdesk : {}", tr("bienvenue", "welcome")));
        unsafe {
            let _ = SetWindowTextW(h, PCWSTR(t.as_ptr()));
        }
    }
}

/// Ouvre la fenêtre de réglages (ou la ramène devant si elle est déjà ouverte).
pub fn open() {
    crate::devant::quitter(); // sinon la fenêtre s'ouvrirait derrière le voile
    if let Some(h) = with_ui(|u| u.hwnd) {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            hIcon: stash::app_icon(false),
            hIconSm: stash::app_icon(true),
            lpszClassName: w!("FerrisdeskReglages"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let title = wide(&title());
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("FerrisdeskReglages"),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            100,
            100,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        ) else {
            return;
        };

        let glass = apply_backdrop(hwnd);
        let ui = Ui {
            hwnd,
            scale: 1.0,
            glass,
            canvas: Canvas::new(1, 1),
            surface: Surface::new(1, 1),
            text: Text::new(),
            tab: 0,
            hits: Vec::new(),
            hover: None,
            drag: None,
            scroll: 0.0,
            content_h: 0.0,
            saisie: None,
            viser_ville: false,
            capture: None,
            retour: sauvegarde::avant().map(|s| s.date()),
            avis: None,
            viser_avis: false,
        };
        UI.with(|u| *u.borrow_mut() = Some(ui));
        fit_to_dpi(hwnd, GetDpiForWindow(hwnd), None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn title() -> String {
    tr("Réglages de Ferrisdesk", "Ferrisdesk settings").to_string()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Active le verre dépoli (Acrylic) et la barre de titre sombre ou claire.
unsafe fn apply_backdrop(hwnd: HWND) -> bool {
    let dark: BOOL = is_dark().into();
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
    let kind = DWMSBT_TRANSIENTWINDOW;
    let ok = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const c_void, 4).is_ok();
    if ok {
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
    ok
}

/// Taille et position de la fenêtre selon la mise à l'échelle de l'écran.
unsafe fn fit_to_dpi(hwnd: HWND, dpi: u32, suggested: Option<&RECT>) {
    let scale = dpi as f32 / 96.0;
    with_ui(|u| u.scale = scale);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut r = RECT { left: 0, top: 0, right: (W * scale) as i32, bottom: (H * scale) as i32 };
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = match suggested {
        Some(s) => (s.left, s.top),
        None => {
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2)
        }
    };
    let _ = SetWindowPos(hwnd, HWND::default(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

// ---------------------------------------------------------------------------
// Dessin

impl Ui {
    fn paint(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = (rc.right.max(1), rc.bottom.max(1));
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
        let pal = palette();
        if self.glass {
            self.canvas.px.fill(0);
        } else {
            let [r, g, b] = pal.solid;
            self.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
        }
        self.hits.clear();
        self.draw_sidebar(&pal);
        self.draw_content(&pal);

        unsafe {
            if self.surface.bits.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let dc = GetDC(self.hwnd);
            let _ = BitBlt(dc, 0, 0, w, h, self.surface.dc, 0, 0, SRCCOPY);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn hot(&self, r: (f32, f32, f32, f32)) -> bool {
        self.hover.and_then(|i| self.hits.get(i)).is_some_and(|h| h.r == r)
    }

    fn label(&mut self, x: f32, y: f32, s: &str, px: f32, rgb: [u8; 3]) {
        let all = |_: i32, _: i32| true;
        self.text.draw(&mut self.canvas, x, y, s, px * self.scale, rgb, 1.0, &all);
    }

    fn draw_sidebar(&mut self, p: &Pal) {
        if self.tab == ACCUEIL {
            return;
        }
        let s = self.scale;
        // Bande latérale un peu plus marquée que le contenu.
        let (c, a) = p.card;
        self.canvas.fill_round_rect(0.0, 0.0, SIDE * s, self.canvas.h as f32, 0.0, c, a * 0.6);
        self.label(24.0 * s, 22.0 * s, "Ferrisdesk", 22.0, p.text);
        self.label(24.0 * s, 52.0 * s, concat!("Version ", env!("CARGO_PKG_VERSION")), 12.0, p.sub);
        for (rang, i) in onglet::ORDRE.into_iter().enumerate() {
            let r = (12.0 * s, (92.0 + rang as f32 * 44.0) * s, (SIDE - 24.0) * s, 38.0 * s);
            let sel = self.tab == i;
            if sel || self.hot(r) {
                let (c, a) = if sel { p.card_hot } else { p.card };
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 6.0 * s, c, a + 0.04);
            }
            if sel {
                self.canvas.fill_round_rect(r.0, r.1 + 10.0 * s, 3.0 * s, r.3 - 20.0 * s, 1.5 * s, p.accent, 1.0);
            }
            self.label(r.0 + 16.0 * s, r.1 + 10.0 * s, onglet::nom(i), 14.0, p.text);
            self.hits.push(Hit { r, act: Act::Tab(i) });
        }
    }

    /// Le contenu de l'onglet. Chaque partie suit le même ordre : l'afficher ou non,
    /// Apparence (couleur, effet, opacité, taille), ce qu'elle contient, son comportement.
    fn draw_content(&mut self, p: &Pal) {
        let s = self.scale;
        let (x, w) = if self.tab == ACCUEIL {
            (90.0 * s, self.canvas.w as f32 - 180.0 * s)
        } else {
            ((SIDE + 32.0) * s, self.canvas.w as f32 - (SIDE + 64.0) * s)
        };
        let mut y = 24.0 * s - self.scroll;
        let y_start = y;
        let c = config::get();
        if self.tab != ACCUEIL {
            self.label(x, y, onglet::nom(self.tab), 26.0, p.text);
            y += 58.0 * s;
        }
        match self.tab {
            ACCUEIL => self.accueil(p, x, &mut y, w, &c),
            onglet::GENERAL => self.onglet_general(p, x, &mut y, w, &c),
            onglet::RABAT => self.onglet_rabat(p, x, &mut y, w, &c),
            onglet::ENCLOS => self.onglet_enclos(p, x, &mut y, w, &c),
            onglet::WIDGETS => self.onglet_widgets(p, x, &mut y, w, &c),
            onglet::ILOT => self.onglet_ilot(p, x, &mut y, w, &c),
            onglet::DOCK => self.onglet_dock(p, x, &mut y, w, &c),
            onglet::APPLIS => self.onglet_applis(p, x, &mut y, w, &c),
            onglet::MOSAIQUE => self.onglet_mosaique(p, x, &mut y, w, &c),
            onglet::BUREAUX => self.onglet_bureaux(p, x, &mut y, w, &c),
            onglet::PERF => self.onglet_perf(p, x, &mut y, w, &c),
            onglet::RACCOURCIS => self.onglet_raccourcis(p, x, &mut y, w, &c),
            _ => self.onglet_a_propos(p, x, &mut y, w, &c),
        }
        self.content_h = y - y_start + 24.0 * s;
        // Petite barre de défilement quand le contenu dépasse.
        let view = self.canvas.h as f32;
        if self.content_h > view {
            let bar = (view * view / self.content_h).max(30.0 * s);
            let max = self.content_h - view + 24.0 * s;
            let by = (view - bar) * (self.scroll / max).min(1.0);
            let (c, a) = p.track;
            self.canvas.fill_round_rect(self.canvas.w as f32 - 8.0 * s, by + 4.0 * s, 4.0 * s, bar - 8.0 * s, 2.0 * s, c, a + 0.15);
        }
    }

    fn onglet_general(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        const LANGUES: [Langue; 3] = [Langue::Auto, Langue::Fr, Langue::En];
        const THEMES: [Theme; 3] = [Theme::Systeme, Theme::Sombre, Theme::Clair];
        self.choix(p, x, y, w, tr("Langue", "Language"), &[tr("Celle de Windows", "Same as Windows"), "Français", "English"], &LANGUES, c.langue, |c, v| c.langue = v);
        self.choix(p, x, y, w, tr("Thème de cette fenêtre et des menus", "Theme of this window and the menus"), &[tr("Celui de Windows", "Same as Windows"), tr("Sombre", "Dark"), tr("Clair", "Light")], &THEMES, c.theme, |c, v| c.theme = v);
        self.section(p, x, y, "Windows");
        let auto = stash::autostart_enabled();
        self.toggle(p, x, y, w, tr("Démarrer avec Windows", "Start with Windows"), tr("Ferrisdesk se lance à l'ouverture de session.", "Ferrisdesk starts when you sign in."), auto, Act::Autostart(!auto));
        if !magasin::oui() {
            self.option(
                p, x, y, w,
                tr("Menu clic droit du bureau", "Desktop right-click menu"),
                tr("Ajoute « Réglages de Ferrisdesk ». Sous Windows 11, il est dans « Afficher plus d'options ».", "Adds “Ferrisdesk settings”. On Windows 11, it is under “Show more options”."),
                c.menu_bureau,
                |c| c.menu_bureau = !c.menu_bureau,
            );
        }
        self.option(
            p, x, y, w,
            tr("Menus en verre dépoli", "Frosted glass menus"),
            tr("Les menus clic droit de Ferrisdesk, comme ceux de Windows 11.", "Ferrisdesk's right-click menus, like those of Windows 11."),
            c.menus_verre,
            |c| c.menus_verre = !c.menus_verre,
        );
        self.option(
            p, x, y, w,
            tr("Impr écran ouvre la capture", "Print Screen opens screen capture"),
            tr("Choisis une zone de l'écran, comme avec Win + Maj + S.", "Pick an area of the screen, as with Win + Shift + S."),
            c.impr_ecran,
            |c| c.impr_ecran = !c.impr_ecran,
        );
        self.section(p, x, y, tr("Sauvegarde", "Backup"));
        self.note(
            p, x, y, w,
            tr(
                "Tes réglages, tes enclos, tes widgets et ton dock dans un seul fichier, pour les retrouver après une réinstallation ou sur un autre PC. Tes fichiers n'y sont pas : copie-les à part.",
                "Your settings, pens, widgets and dock in a single file, to get them back after a reinstall or on another PC. Your files are not in it: copy them separately.",
            ),
        );
        self.button_row(
            p, x, y,
            vec![
                (tr("Enregistrer une sauvegarde…", "Save a backup…"), Act::Sauvegarde(SAUVER)),
                (tr("Restaurer une sauvegarde…", "Restore a backup…"), Act::Sauvegarde(RESTAURER)),
            ],
        );
        if let Some(d) = self.retour.clone() {
            self.button(p, x, y, &format!("{} {d}…", tr("Revenir à l'état du", "Go back to")), Act::Sauvegarde(REVENIR));
        }
        if let Some(t) = self.avis.clone() {
            if std::mem::take(&mut self.viser_avis) {
                self.scroll = (self.scroll + *y - self.canvas.h as f32 + 60.0 * self.scale).max(0.0);
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_REDESSINER, WPARAM(0), LPARAM(0));
                }
            }
            self.note(&Pal { sub: p.text, ..*p }, x, y, w, &t);
        }
        self.section(p, x, y, tr("Réinitialiser", "Reset"));
        self.note(p, x, y, w, tr("Tes enclos, tes widgets, tes fichiers et tes applis gardées ne changent pas.", "Your pens, widgets, files and kept apps do not change."));
        self.button(p, x, y, tr("Remettre les réglages par défaut…", "Reset all settings…"), Act::Reset);
    }

    fn onglet_rabat(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        const COINS: [Coin; 4] = [Coin::HautGauche, Coin::HautDroite, Coin::BasGauche, Coin::BasDroite];
        const FONDS: [CouleurReserve; 4] = [CouleurReserve::Sombre, CouleurReserve::Graphite, CouleurReserve::BleuNuit, CouleurReserve::Accent];
        self.toggle_rabat(p, x, y, w, c);
        if !c.rabat {
            return self.note(p, x, y, w, tr("Active-le pour voir ses réglages.", "Turn it on to see its settings."));
        }
        self.option(
            p, x, y, w,
            tr("Toujours au-dessus des fenêtres", "Always on top of windows"),
            tr("Sinon, le rabat reste sur le bureau, sous les fenêtres.", "Otherwise the flap stays on the desktop, under the windows."),
            c.au_dessus,
            |c| c.au_dessus = !c.au_dessus,
        );
        // (Sous les fenêtres, un jeu en plein écran le recouvre déjà.)
        if c.au_dessus {
            self.option(p, x, y, w, tr("Cacher en plein écran", "Hide in full screen"), tr("Pendant les jeux, les vidéos et les présentations.", "During games, videos and presentations."), c.rabat_plein_ecran, |c| c.rabat_plein_ecran = !c.rabat_plein_ecran);
        }
        self.section(p, x, y, tr("Apparence", "Appearance"));
        self.choix(p, x, y, w, tr("Couleur de la réserve", "Stash color"), &[tr("Noir", "Black"), "Graphite", tr("Bleu nuit", "Midnight"), tr("Accent Windows", "Windows accent")], &FONDS, c.couleur_reserve, |c, v| c.couleur_reserve = v);
        self.choix(p, x, y, w, tr("Dos du rabat", "Back of the flap"), &[tr("Fond d'écran en direct", "Live wallpaper"), tr("Papier", "Paper")], &[DosRabat::FondEcran, DosRabat::Papier], c.dos_rabat, |c, v| c.dos_rabat = v);
        self.slider(p, x, y, w, tr("Taille ouvert", "Size when open"), c.taille_ouvert, config::OUVERT_MIN, config::OUVERT_MAX, "px", |c, v| c.taille_ouvert = v);
        self.slider(p, x, y, w, tr("Taille replié", "Size when folded"), c.taille_ferme, config::FERME_MIN, config::FERME_MAX, "px", |c, v| c.taille_ferme = v);
        self.section(p, x, y, tr("Emplacement", "Placement"));
        self.choix(p, x, y, w, tr("Coin de l'écran", "Screen corner"), &[tr("Haut gauche", "Top left"), tr("Haut droite", "Top right"), tr("Bas gauche", "Bottom left"), tr("Bas droite", "Bottom right")], &COINS, c.coin, |c, v| c.coin = v);
        self.button(p, x, y, tr("Ouvrir le dossier de la réserve", "Open the stash folder"), Act::OpenStash);
    }

    fn onglet_enclos(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.button_row(
            p, x, y,
            vec![
                (tr("+ Nouvel enclos", "+ New pen"), Act::Enclos(enclos::CMD_NEW)),
                (tr("+ Enclos d'un dossier…", "+ Folder pen…"), Act::Enclos(enclos::CMD_NEW_FOLDER)),
                (tr("Ranger le bureau", "Tidy the desktop"), Act::Enclos(enclos::CMD_TIDY)),
            ],
        );
        self.section(p, x, y, tr("Apparence", "Appearance"));
        let note = tr("Pour tous les enclos. Pour un seul : clic droit dessus → Couleur.", "For all pens. For one only: right-click it → Color.");
        self.couleurs(p, x, y, w, enclos::couleur_commune(), note, |i, _| Act::Enclos(enclos::CMD_COULEUR + i));
        self.effet(p, x, y, w, c.enclos_effet, |c, v| c.enclos_effet = v);
        self.slider(p, x, y, w, tr("Opacité", "Opacity"), c.enclos_opacite, 0, 100, "%", |c, v| c.enclos_opacite = v);
        self.transparence(p, x, y, w, c.enclos_transparence, |c, v| c.enclos_transparence = v);
        const TAILLES: [TailleIcones; 3] = [TailleIcones::Petite, TailleIcones::Moyenne, TailleIcones::Grande];
        self.choix(p, x, y, w, tr("Taille des icônes", "Icon size"), &[tr("Petite", "Small"), tr("Moyenne", "Medium"), tr("Grande", "Large")], &TAILLES, c.enclos_icones, |c, v| c.enclos_icones = v);
        self.option(
            p, x, y, w,
            tr("Masquer la barre de titre", "Hide the title bar"),
            tr("Pour tous, sauf ceux réglés à part (clic droit sur l'enclos → Barre de titre).", "For all pens, except those set on their own (right-click a pen → Title bar)."),
            c.enclos_titre_masque,
            |c| c.enclos_titre_masque = !c.enclos_titre_masque,
        );
        self.note(p, x, y, w, tr("Le + de la barre de titre ajoute un onglet à l'enclos.", "The + in the title bar adds a tab to the pen."));
        if c.enclos_titre_masque {
            self.option(
                p, x, y, w,
                tr("La montrer au passage de la souris", "Show it when the mouse passes over"),
                tr("Sinon elle reste cachée : déplace l'enclos par son bord haut.", "Otherwise it stays hidden: drag the pen by its top edge."),
                c.enclos_titre_survol,
                |c| c.enclos_titre_survol = !c.enclos_titre_survol,
            );
        }
        self.section(p, x, y, tr("Comportement", "Behavior"));
        self.option(
            p, x, y, w,
            tr("Verrouiller les enclos et les widgets", "Lock pens and widgets"),
            tr("On ne peut plus les déplacer ni changer leur taille.", "They can no longer be moved or resized."),
            c.enclos_verrou,
            |c| c.enclos_verrou = !c.enclos_verrou,
        );
        self.option(
            p, x, y, w,
            tr("Déplier au survol", "Unroll on hover"),
            tr("Pour les enclos repliés (double-clic sur leur titre).", "For rolled-up pens (double-click their title)."),
            c.enclos_survol,
            |c| c.enclos_survol = !c.enclos_survol,
        );
        self.option(
            p, x, y, w,
            tr("Ranger les nouveaux fichiers du bureau", "Sort new desktop files"),
            tr("Selon la règle de tri de chaque enclos (clic droit → Règle de tri).", "Using each pen's rule (right-click → Sorting rule)."),
            c.enclos_tri_auto,
            |c| c.enclos_tri_auto = !c.enclos_tri_auto,
        );
        self.section(p, x, y, tr("Souris sur le bureau vide", "Mouse on the empty desktop"));
        self.option(
            p, x, y, w,
            tr("Dessiner un rectangle", "Draw a rectangle"),
            tr("Propose d'y créer un enclos ou un widget.", "Offers to create a pen or a widget there."),
            c.enclos_dessiner,
            |c| c.enclos_dessiner = !c.enclos_dessiner,
        );
        self.option(
            p, x, y, w,
            tr("Double-clic pour cacher les enclos", "Double-click to hide the pens"),
            tr("Un autre double-clic les ramène.", "Double-click again to bring them back."),
            c.enclos_double_clic,
            |c| c.enclos_double_clic = !c.enclos_double_clic,
        );
        if c.enclos_double_clic {
            self.option(
                p, x, y, w,
                tr("Cacher aussi les icônes du bureau", "Also hide the desktop icons"),
                tr("Le bureau devient complètement vide.", "The desktop becomes completely empty."),
                c.enclos_cacher_icones,
                |c| c.enclos_cacher_icones = !c.enclos_cacher_icones,
            );
        }
    }

    fn onglet_widgets(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.button_row(
            p, x, y,
            vec![
                (tr("+ Horloge", "+ Clock"), Act::Widget(0)),
                (tr("+ Calendrier", "+ Calendar"), Act::Widget(1)),
                (tr("+ Mémo", "+ Memo"), Act::Widget(2)),
                (tr("+ Performances", "+ Performance"), Act::Widget(3)),
            ],
        );
        self.note(p, x, y, w, tr("Tire un widget pour le déplacer, ses bords pour changer sa taille. Clic droit : ses options.", "Drag a widget to move it, its edges to resize it. Right-click it for its options."));
        self.section(p, x, y, tr("Apparence", "Appearance"));
        let note = tr("Pour tous les widgets. Pour un seul : clic droit dessus → Couleur.", "For all widgets. For one only: right-click it → Color.");
        self.couleurs(p, x, y, w, crate::widgets::couleur_commune(), note, |i, _| Act::Widget(crate::widgets::CMD_COULEUR + i));
        self.effet(p, x, y, w, c.widget_effet, |c, v| c.widget_effet = v);
        self.slider(p, x, y, w, tr("Opacité", "Opacity"), c.widget_opacite, 0, 100, "%", |c, v| c.widget_opacite = v);
        self.transparence(p, x, y, w, c.widget_transparence, |c, v| c.widget_transparence = v);
        self.section(p, x, y, tr("Horloge", "Clock"));
        self.option(p, x, y, w, tr("Secondes", "Seconds"), tr("Double-clic sur l'horloge : à aiguilles ou en chiffres.", "Double-click the clock to switch between analog and digital."), c.widget_secondes, |c| c.widget_secondes = !c.widget_secondes);
        self.section(p, x, y, tr("Agenda du calendrier", "Calendar events"));
        let s = self.scale;
        let src = if c.agenda_source.is_empty() { tr("Aucun agenda.", "No calendar.").to_string() } else { c.agenda_source.clone() };
        let court: String = if src.chars().count() > 70 { format!("{}…", src.chars().take(70).collect::<String>()) } else { src };
        self.label(x, *y, &court, 12.5, p.text);
        *y += 22.0 * s;
        let etat = crate::agenda::status().lock().map(|s| s.clone()).unwrap_or_default();
        if !etat.is_empty() {
            self.note(p, x, y, w, &etat);
        }
        self.note(
            p, x, y, w,
            tr(
                "Pour l'ajouter : copie son lien .ics (Google Agenda : « adresse secrète au format iCal »), puis clic droit sur le widget Calendrier. Le lien reste sur ton PC ; Ferrisdesk le relit toutes les 30 minutes.",
                "To add one: copy its .ics link (Google Calendar: “secret address in iCal format”), then right-click the Calendar widget. The link stays on your PC; Ferrisdesk reads it every 30 minutes.",
            ),
        );
    }

    fn onglet_ilot(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        const FORMES: [IlotStyle; 3] = [IlotStyle::Pilule, IlotStyle::Encoche, IlotStyle::Barre];
        const POSITIONS: [IlotPosition; 3] = [IlotPosition::Gauche, IlotPosition::Centre, IlotPosition::Droite];
        self.option(
            p, x, y, w,
            tr("Afficher l'îlot", "Show the island"),
            tr("En haut de l'écran. Un clic l'ouvre.", "At the top of the screen. Click it to open it."),
            c.ilot,
            |c| c.ilot = !c.ilot,
        );
        if !c.ilot {
            return self.note(p, x, y, w, tr("Active-le pour voir ses réglages.", "Turn it on to see its settings."));
        }
        self.option(p, x, y, w, tr("Sur chaque écran", "On every screen"), tr("Sinon, seulement sur l'écran principal.", "Otherwise, only on the main screen."), c.ilot_tous_ecrans, |c| c.ilot_tous_ecrans = !c.ilot_tous_ecrans);

        self.section(p, x, y, tr("Apparence", "Appearance"));
        self.couleurs(p, x, y, w, Some(c.ilot_couleur), "", |_, v| Act::Set(Box::new(move |c| c.ilot_couleur = v)));
        self.effet(p, x, y, w, c.ilot_effet, |c, v| c.ilot_effet = v);
        self.slider(p, x, y, w, tr("Opacité", "Opacity"), c.ilot_opacite, 0, 100, "%", |c, v| c.ilot_opacite = v);
        self.transparence(p, x, y, w, c.ilot_transparence, |c, v| c.ilot_transparence = v);
        self.slider(p, x, y, w, tr("Taille", "Size"), c.ilot_taille, 70, 160, "%", |c, v| c.ilot_taille = v);
        self.choix(p, x, y, w, tr("Forme", "Shape"), &[tr("Pilule", "Pill"), tr("Encoche", "Notch"), tr("Barre", "Bar")], &FORMES, c.ilot_style, |c, v| c.ilot_style = v);
        self.choix(p, x, y, w, tr("Position", "Position"), &[tr("Gauche", "Left"), tr("Centre", "Center"), tr("Droite", "Right")], &POSITIONS, c.ilot_position, |c, v| c.ilot_position = v);

        self.section(p, x, y, tr("À côté de l'heure", "Next to the time"));
        self.option(p, x, y, w, tr("Secondes", "Seconds"), tr("10:42:07 au lieu de 10:42.", "10:42:07 instead of 10:42."), c.ilot_secondes, |c| c.ilot_secondes = !c.ilot_secondes);
        self.option(p, x, y, w, tr("Date", "Date"), tr("Le jour et le mois.", "The day and month."), c.ilot_date, |c| c.ilot_date = !c.ilot_date);
        self.option(
            p, x, y, w,
            tr("Météo", "Weather"),
            tr("La position de ta ville est envoyée à open-meteo.com.", "Your city's location is sent to open-meteo.com."),
            c.ilot_meteo,
            |c| c.ilot_meteo = !c.ilot_meteo,
        );
        if c.ilot_meteo {
            self.champ_ville(p, x, y, w, &c.meteo_ville);
        }
        self.option(p, x, y, w, tr("Cloche des notifications", "Notification bell"), tr("Et leur liste dans l'îlot ouvert.", "And their list in the open island."), c.ilot_notifs, |c| c.ilot_notifs = !c.ilot_notifs);
        self.option(p, x, y, w, tr("Morceau en cours", "Now playing"), tr("Titre et pochette. L'onglet Lecture est là dans tous les cas.", "Title and cover. The Player tab is there either way."), c.ilot_media, |c| c.ilot_media = !c.ilot_media);
        if !magasin::oui() {
            self.option(
                p, x, y, w,
                tr("Mises à jour des applis", "App updates"),
                tr("Leur nombre. Ferrisdesk cherche alors toutes les 3 heures.", "How many there are. Ferrisdesk then checks every 3 hours."),
                c.ilot_maj,
                |c| c.ilot_maj = !c.ilot_maj,
            );
        }
        self.option(
            p, x, y, w,
            tr("Micro et caméra", "Microphone and camera"),
            tr("Un signe quand une appli s'en sert. Son nom est sous la souris. Ferrisdesk n'écoute et ne filme jamais.", "A sign when an app is using them. Point at it for the app's name. Ferrisdesk never listens or records."),
            c.ilot_temoin,
            |c| c.ilot_temoin = !c.ilot_temoin,
        );
        self.option(p, x, y, w, tr("Batterie", "Battery"), tr("Sur les portables seulement.", "Laptops only."), c.ilot_batterie, |c| c.ilot_batterie = !c.ilot_batterie);
        self.button(p, x, y, tr("Performances du PC…", "PC performance…"), Act::Tab(onglet::PERF));

        self.section(p, x, y, tr("Applis épinglées", "Pinned apps"));
        self.option(
            p, x, y, w,
            tr("Épingler depuis le menu Démarrer de Windows", "Pin from the Windows Start menu"),
            tr("Fais un clic droit sur une appli : l'îlot propose de l'épingler.", "Right-click an app there: the island offers to pin it."),
            c.ilot_demarrer,
            |c| c.ilot_demarrer = !c.ilot_demarrer,
        );
        self.note(p, x, y, w, tr("Dans la vue des applis de Ferrisdesk : clic droit sur l'appli → Épingler sur l'îlot.", "In Ferrisdesk's app view: right-click the app → Pin to the island."));

        self.section(p, x, y, tr("Volume et notifications", "Volume and notifications"));
        self.option(
            p, x, y, w,
            tr("Volume dans l'îlot", "Volume in the island"),
            tr("Remplace la barre de volume de Windows, en bas de l'écran.", "Replaces the Windows volume bar at the bottom of the screen."),
            c.remplace_volume,
            |c| c.remplace_volume = !c.remplace_volume,
        );
        self.option(
            p, x, y, w,
            tr("Molette = volume", "Wheel = volume"),
            tr("Sur l'îlot : molette pour le volume, clic molette pour couper le son.", "On the island: scroll for volume, middle-click to mute."),
            c.ilot_molette,
            |c| c.ilot_molette = !c.ilot_molette,
        );
        self.option(
            p, x, y, w,
            tr("Annoncer les nouvelles notifications", "Announce new notifications"),
            tr("Elles s'affichent 6 secondes sous l'îlot. Un clic les ouvre.", "They show for 6 seconds under the island. Click to open them."),
            c.ilot_notif_annonce,
            |c| c.ilot_notif_annonce = !c.ilot_notif_annonce,
        );
        self.option(
            p, x, y, w,
            tr("Masquer les bulles de Windows", "Hide the Windows pop-ups"),
            tr("L'îlot annonce les notifications à leur place, sans leurs boutons (répondre, reporter…).", "The island announces notifications instead, without their buttons (reply, snooze…)."),
            c.remplace_bulles,
            // L'îlot doit alors pouvoir les montrer.
            |c| {
                c.remplace_bulles = !c.remplace_bulles;
                if c.remplace_bulles {
                    (c.ilot_notifs, c.ilot_notif_annonce) = (true, true);
                }
            },
        );

        self.section(p, x, y, tr("Étagère et presse-papiers", "Shelf and clipboard"));
        self.option(
            p, x, y, w,
            tr("S'ouvrir sur l'accueil", "Open on the home page"),
            tr("Un résumé : heure, météo, agenda, morceau, notifications, dernière copie. Sinon, le dernier onglet vu.", "A summary: time, weather, calendar, track, notifications, last copy. Otherwise, the last tab you used."),
            c.ilot_accueil,
            |c| c.ilot_accueil = !c.ilot_accueil,
        );
        self.option(p, x, y, w, tr("Étagère", "Shelf"), tr("Dépose des fichiers sur l'îlot pour les garder sous la main.", "Drop files on the island to keep them at hand."), c.ilot_etagere, |c| c.ilot_etagere = !c.ilot_etagere);
        self.option(
            p, x, y, w,
            tr("Historique du presse-papiers", "Clipboard history"),
            tr("Textes (mots de passe compris), images et fichiers : les 50 derniers, plus ceux que tu épingles.", "Texts (passwords included), pictures and files: the last 50, plus the ones you pin."),
            c.ilot_presse,
            |c| c.ilot_presse = !c.ilot_presse,
        );
        if c.ilot_presse {
            self.option(p, x, y, w, tr("Coller aussitôt", "Paste right away"), tr("Un clic sur une copie la colle dans la fenêtre d'avant. Avec Ctrl : copier seulement.", "A click on an item pastes it in the previous window. With Ctrl: only copies it."), c.presse_coller, |c| c.presse_coller = !c.presse_coller);
            self.option(p, x, y, w, tr("Montrer les images copiées", "Show copied pictures"), tr("Une capture d'écran attend un instant sous l'îlot : glisse-la où tu veux.", "A screenshot waits below the island for a moment: drag it anywhere."), c.presse_images, |c| c.presse_images = !c.presse_images);
            self.option(p, x, y, w, tr("Retrouver l'historique après un redémarrage", "Keep the history after a restart"), tr("Il est alors écrit sur le disque, chiffré pour ton compte Windows. Sinon, seules les copies épinglées le sont.", "It is then written to disk, encrypted for your Windows account. Otherwise only pinned items are."), c.presse_garder, |c| c.presse_garder = !c.presse_garder);
        }
        self.option(p, x, y, w, tr("Signaler les copies", "Show when something is copied"), tr("« Copié » s'affiche un instant dans l'îlot.", "“Copied” shows briefly in the island."), c.ilot_bulle_copie, |c| c.ilot_bulle_copie = !c.ilot_bulle_copie);

        self.section(p, x, y, tr("Minuteur", "Timer"));
        self.option(p, x, y, w, tr("Son à la fin", "Sound at the end"), tr("Du minuteur et de chaque phase du Pomodoro.", "Of the timer and of each Pomodoro phase."), c.ilot_son, |c| c.ilot_son = !c.ilot_son);
        self.slider(p, x, y, w, tr("Pomodoro : concentration", "Pomodoro: focus"), c.pomodoro_travail, 5, 90, "min", |c, v| c.pomodoro_travail = v);
        self.slider(p, x, y, w, tr("Pomodoro : pause", "Pomodoro: break"), c.pomodoro_pause, 1, 30, "min", |c, v| c.pomodoro_pause = v);

        self.section(p, x, y, tr("Quand le cacher", "When to hide it"));
        self.masquer(p, x, y, w, c.ilot_auto, c.ilot_auto_max, tr("L'îlot revient quand la souris touche le haut de l'écran.", "The island comes back when the mouse touches the top of the screen."), |c| c.ilot_auto = !c.ilot_auto, |c| c.ilot_auto_max = !c.ilot_auto_max);
        self.option(p, x, y, w, tr("Réduire en fine ligne", "Shrink to a thin line"), tr("L'îlot revient quand la souris s'en approche.", "The island comes back when the mouse gets close."), c.ilot_ligne, |c| c.ilot_ligne = !c.ilot_ligne);
        self.option(p, x, y, w, tr("Cacher en plein écran", "Hide in full screen"), tr("Pendant les jeux, les vidéos et les présentations.", "During games, videos and presentations."), c.ilot_plein_ecran, |c| c.ilot_plein_ecran = !c.ilot_plein_ecran);
        self.note(p, x, y, w, tr("Il se cache aussi quand l'une de ces applis est devant. Pour en ajouter une : clic droit sur l'îlot pendant que tu l'utilises.", "It also hides while one of these apps is in front. To add one: right-click the island while you are using it."));
        if c.ilot_discret.is_empty() {
            self.label(x, *y, tr("Aucune appli.", "No app."), 12.5, p.text);
            *y += 26.0 * self.scale;
        }
        for app in &c.ilot_discret {
            let a = app.clone();
            self.button(p, x, y, &format!("{app}   ×"), Act::Set(Box::new(move |c| c.ilot_discret.retain(|x| *x != a))));
        }
    }

    fn onglet_dock(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.option(
            p, x, y, w,
            tr("Afficher le dock", "Show the dock"),
            tr("Les applis que tu gardes et celles qui sont ouvertes.", "The apps you keep and the open ones."),
            c.dock,
            |c| c.dock = !c.dock,
        );
        if !c.dock {
            return self.note(p, x, y, w, tr("Active-le pour voir ses réglages.", "Turn it on to see its settings."));
        }
        self.choix(p, x, y, w, tr("Bord de l'écran", "Screen edge"), &[tr("Bas", "Bottom"), tr("Haut", "Top"), tr("Gauche", "Left"), tr("Droite", "Right")], &DockCote::TOUS, c.dock_cote, |c, v| c.dock_cote = v);
        self.option(
            p, x, y, w,
            tr("Remplacer la barre des tâches", "Replace the taskbar"),
            tr("Celle de Windows est cachée tant que Ferrisdesk tourne.", "The Windows one is hidden while Ferrisdesk runs."),
            c.dock_barre,
            |c| c.dock_barre = !c.dock_barre,
        );
        self.button(p, x, y, tr("Bouton Démarrer…", "Start button…"), Act::Tab(onglet::APPLIS));
        if c.dock_barre && !c.lanceur && crate::demarrer::deux_places() {
            self.option(
                p, x, y, w,
                tr("Menu Démarrer près de son icône", "Start menu near its icon"),
                tr("Il s'ouvre à gauche ou au centre de l'écran, du côté de l'icône.", "It opens on the left or in the center of the screen, on the icon's side."),
                c.dock_menu_suit,
                |c| c.dock_menu_suit = !c.dock_menu_suit,
            );
        }
        self.option(p, x, y, w, tr("Sur chaque écran", "On every screen"), tr("Sinon, seulement sur l'écran principal.", "Otherwise, only on the main screen."), c.dock_tous_ecrans, |c| c.dock_tous_ecrans = !c.dock_tous_ecrans);
        if c.dock_tous_ecrans {
            self.option(p, x, y, w, tr("Fenêtres de son écran seulement", "Its own screen's windows only"), tr("Chaque dock montre ce qui est ouvert sur son écran.", "Each dock shows what is open on its screen."), c.dock_fenetres_ecran, |c| c.dock_fenetres_ecran = !c.dock_fenetres_ecran);
            self.option(p, x, y, w, tr("Applis et dossiers propres à chaque écran", "Kept apps and folders separate for each screen"), tr("Garder ou retirer une appli ou un dossier ne change que ce dock.", "Keeping or removing an app or a folder only changes that dock."), c.dock_par_ecran, |c| c.dock_par_ecran = !c.dock_par_ecran);
        }

        self.section(p, x, y, tr("Apparence", "Appearance"));
        self.couleurs(p, x, y, w, Some(c.dock_couleur), "", |_, v| Act::Set(Box::new(move |c| c.dock_couleur = v)));
        self.effet(p, x, y, w, c.dock_effet, |c, v| c.dock_effet = v);
        self.slider(p, x, y, w, tr("Opacité", "Opacity"), c.dock_opacite, 0, 100, "%", |c, v| c.dock_opacite = v);
        self.transparence(p, x, y, w, c.dock_transparence, |c, v| c.dock_transparence = v);
        self.slider(p, x, y, w, tr("Taille des icônes", "Icon size"), c.dock_taille, 28, 96, "px", |c, v| c.dock_taille = v);
        self.option(p, x, y, w, tr("Effet loupe", "Magnification"), tr("Les icônes grossissent sous la souris.", "Icons grow under the mouse."), c.dock_loupe, |c| c.dock_loupe = !c.dock_loupe);

        self.section(p, x, y, tr("Ce qu'il montre", "What it shows"));
        self.option(p, x, y, w, tr("Aperçus au survol", "Previews on hover"), tr("Les fenêtres de l'appli, en miniature.", "The app's windows, as thumbnails."), c.dock_apercus, |c| c.dock_apercus = !c.dock_apercus);
        self.option(p, x, y, w, tr("Pastilles", "Badges"), tr("Messages non lus, fenêtre qui réclame ton attention, Corbeille.", "Unread messages, windows asking for attention, Recycle Bin."), c.dock_pastilles, |c| c.dock_pastilles = !c.dock_pastilles);
        self.option(p, x, y, w, tr("Fenêtres réduites à part", "Separate minimized windows"), tr("Chacune a aussi sa vignette, après les applis.", "Each one also gets its own tile, after the apps."), c.dock_reduites, |c| c.dock_reduites = !c.dock_reduites);
        self.option(
            p, x, y, w,
            tr("Zone de notification", "Notification area"),
            tr("Icônes des applis, réseau et volume. Sinon, elle est dans un onglet de l'îlot.", "App icons, network and volume. Otherwise, it is in an island tab."),
            c.dock_zone,
            |c| c.dock_zone = !c.dock_zone,
        );
        if c.dock_zone {
            self.option(p, x, y, w, tr("Langue du clavier", "Keyboard language"), tr("À côté du volume, si tu en as plusieurs dans Windows. Un clic pour changer.", "Next to the volume, if you have more than one in Windows. Click to switch."), c.dock_langue, |c| c.dock_langue = !c.dock_langue);
        }
        self.option(p, x, y, w, tr("Heure", "Clock"), tr("Si le dock remplace la barre des tâches. Sinon, elle est dans l'îlot.", "If the dock replaces the taskbar. Otherwise, it is in the island."), c.dock_heure, |c| c.dock_heure = !c.dock_heure);
        self.button(p, x, y, tr("Performances du PC…", "PC performance…"), Act::Tab(onglet::PERF));

        self.section(p, x, y, tr("Dossiers", "Folders"));
        self.option(p, x, y, w, tr("Montrer le contenu au clic", "Show the contents on click"), tr("À côté du dock. Sinon, le dossier s'ouvre dans l'Explorateur.", "Next to the dock. Otherwise, the folder opens in File Explorer."), c.dock_pile, |c| c.dock_pile = !c.dock_pile);
        self.option(p, x, y, w, tr("Téléchargements", "Downloads"), tr("Ce dossier est dans le dock, avant la Corbeille.", "This folder is in the dock, before the Recycle Bin."), c.dock_telechargements, |c| c.dock_telechargements = !c.dock_telechargements);
        self.button(p, x, y, tr("Ajouter un dossier…", "Add a folder…"), Act::DossierDock);

        self.section(p, x, y, tr("Quand le cacher", "When to hide it"));
        self.masquer(p, x, y, w, c.dock_auto, c.dock_auto_max, tr("Le dock revient quand la souris touche son bord de l'écran.", "The dock comes back when the mouse touches its edge of the screen."), |c| c.dock_auto = !c.dock_auto, |c| c.dock_auto_max = !c.dock_auto_max);
        self.note(p, x, y, w, tr("Pour garder une appli : clic droit sur son icône → Garder dans le dock, ou dépose son raccourci sur le dock. Un dossier peut aussi y être déposé. Un fichier lâché au milieu d'une appli s'ouvre avec elle.", "To keep an app: right-click its icon → Keep in dock, or drop its shortcut on the dock. You can also drop a folder there. A file dropped on the middle of an app opens with it."));
    }

    fn onglet_applis(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.choix(p, x, y, w, tr("Le bouton Démarrer du dock ouvre", "The dock's Start button opens"), &[tr("La vue des applis", "The app view"), tr("Le menu de Windows", "The Windows menu")], &[true, false], c.lanceur, |c, v| c.lanceur = v);
        if !c.lanceur {
            return self.note(p, x, y, w, tr("Tes groupes sont gardés : tu les retrouveras en revenant à la vue des applis.", "Your groups are kept: you will find them when you go back to the app view."));
        }
        self.note(p, x, y, w, tr("Tape pour chercher. Fais glisser une appli en haut pour l'épingler, ou sur une autre pour faire un groupe. Clic droit : plus de choix.", "Type to search. Drag an app to the top to pin it, or onto another one to make a group. Right-click for more."));
        self.option(
            p, x, y, w,
            tr("La touche Windows l'ouvre aussi", "The Windows key opens it too"),
            tr("Win + une autre touche marche comme avant. Ferrisdesk regarde seulement si la touche Windows est appuyée seule ; il ne retient rien.", "Win + another key works as before. Ferrisdesk only checks whether the Windows key is pressed alone; it records nothing."),
            c.lanceur_touche,
            |c| c.lanceur_touche = !c.lanceur_touche,
        );
        self.option(
            p, x, y, w,
            tr("Chercher aussi dans les fichiers", "Search files too"),
            tr("Fichiers, dossiers et programmes absents du menu, sur les disques internes. Seuls les noms sont lus, et rien ne quitte ton PC.", "Files, folders and programs missing from the menu, on internal drives. Only names are read, and nothing leaves your PC."),
            c.lanceur_fichiers,
            |c| c.lanceur_fichiers = !c.lanceur_fichiers,
        );
        if c.lanceur_fichiers {
            self.option(
                p, x, y, w,
                tr("Et sur les lecteurs réseau", "And on network drives"),
                tr("Ceux qui ont une lettre, comme Z:. Leurs résultats peuvent arriver plus tard, et la recherche peut réveiller un serveur en veille.", "The ones with a letter, such as Z:. Their results may come later, and searching may wake a sleeping server."),
                c.lanceur_reseau,
                |c| c.lanceur_reseau = !c.lanceur_reseau,
            );
        }
        const MOTEURS: [config::MoteurWeb; 5] = [config::MoteurWeb::Google, config::MoteurWeb::Bing, config::MoteurWeb::DuckDuckGo, config::MoteurWeb::Qwant, config::MoteurWeb::Aucun];
        self.choix(p, x, y, w, tr("Continuer sur le web avec", "Continue on the web with"), &["Google", "Bing", "DuckDuckGo", "Qwant", tr("Aucun", "None")], &MOTEURS, c.lanceur_web, |c, v| c.lanceur_web = v);
        self.note(p, x, y, w, tr("Ctrl + Entrée, ou le bouton sous les résultats. Rien n'est envoyé avant.", "Ctrl + Enter, or the button below the results. Nothing is sent before that."));
        self.section(p, x, y, tr("Apparence", "Appearance"));
        self.couleurs(p, x, y, w, Some(c.lanceur_couleur), "", |_, v| Act::Set(Box::new(move |c| c.lanceur_couleur = v)));
        self.effet(p, x, y, w, c.lanceur_effet, |c, v| c.lanceur_effet = v);
        self.slider(p, x, y, w, tr("Opacité", "Opacity"), c.lanceur_opacite, 0, 100, "%", |c, v| c.lanceur_opacite = v);
        self.transparence(p, x, y, w, c.lanceur_transparence, |c, v| c.lanceur_transparence = v);
        const TAILLES: [TailleIcones; 3] = [TailleIcones::Petite, TailleIcones::Moyenne, TailleIcones::Grande];
        self.choix(p, x, y, w, tr("Taille des icônes", "Icon size"), &[tr("Petite", "Small"), tr("Moyenne", "Medium"), tr("Grande", "Large")], &TAILLES, c.lanceur_taille, |c, v| c.lanceur_taille = v);
        if !c.lanceur_masquees.is_empty() {
            let t = format!("{} ({})", tr("Remontrer les applis masquées", "Show hidden apps again"), c.lanceur_masquees.len());
            self.button(p, x, y, &t, Act::Set(Box::new(|c| c.lanceur_masquees.clear())));
        }
    }

    fn onglet_bureaux(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.note(p, x, y, w, tr("Ce sont ceux de Windows. Win + Ctrl + flèches passe de l'un à l'autre.", "These are the ones from Windows. Win + Ctrl + arrows moves between them."));
        self.option(
            p, x, y, w,
            tr("Dans l'îlot", "In the island"),
            tr("Un petit écran avec le numéro du bureau. Un clic montre tous les bureaux.", "A small screen with the desktop's number. Click it to see all the desktops."),
            c.ilot_bureaux,
            |c| c.ilot_bureaux = !c.ilot_bureaux,
        );
        if c.ilot_bureaux && !c.ilot {
            self.note(p, x, y, w, tr("L'îlot est masqué pour l'instant.", "The island is hidden for now."));
        }
        self.section(p, x, y, tr("Aperçus sur le bureau", "Previews on the desktop"));
        self.option(
            p, x, y, w,
            tr("Montrer les bureaux en direct", "Show the desktops live"),
            tr("Jusqu'à quatre, sous les fenêtres. Un clic sur l'un d'eux y va.", "Up to four, below the windows. Click one to go there."),
            c.bureaux_apercus,
            |c| c.bureaux_apercus = !c.bureaux_apercus,
        );
        if c.bureaux_apercus {
            self.choix_ecran(p, x, y, w, c);
            self.choix(p, x, y, w, tr("Côté de l'écran", "Side of the screen"), &[tr("Gauche", "Left"), tr("Droite", "Right")], &[BureauxCote::Gauche, BureauxCote::Droite], c.bureaux_cote, |c, v| c.bureaux_cote = v);
            self.slider(p, x, y, w, tr("Taille", "Size"), c.bureaux_taille, 140, 420, "px", |c, v| c.bureaux_taille = v);
            self.slider(p, x, y, w, tr("Inclinaison", "Tilt"), c.bureaux_angle, 0, 35, "°", |c, v| c.bureaux_angle = v);
        }
    }

    /// Des cases à choisir, trois par ligne : les noms sont longs.
    fn grille(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, titre: &str, cases: Vec<(String, bool, Act)>) {
        let s = self.scale;
        *y += 6.0 * s;
        self.label(x, *y, titre, 14.0, p.text);
        *y += 26.0 * s;
        let gap = 6.0 * s;
        let n = cases.len().clamp(1, 3);
        let bw = (w - gap * (n as f32 - 1.0)) / n as f32;
        let lignes = cases.len().div_ceil(n);
        for (i, (nom, choisi, act)) in cases.into_iter().enumerate() {
            let nom = crate::apercu::raccourcir(&mut self.text, &nom, 13.0 * s, bw - 16.0 * s);
            let r = (x + (i % n) as f32 * (bw + gap), *y + (i / n) as f32 * (38.0 * s + gap), bw, 38.0 * s);
            self.case(p, r, &nom, 13.0, choisi, act);
        }
        *y += lignes as f32 * (38.0 * s + gap) + 4.0 * s;
    }

    /// Les écrans et les bureaux de Windows où ranger les fenêtres, s'il y a le choix.
    fn lieux_mosaique(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        fn basculer(l: &mut Vec<String>, cle: &String) {
            match l.iter().position(|v| v == cle) {
                Some(i) => drop(l.remove(i)),
                None => l.push(cle.clone()),
            }
        }
        let ecrans: Vec<_> = ecrans_nommes().into_iter().map(|(nom, e)| (nom, e.cle)).collect();
        let bureaux: Vec<_> = crate::bureaux::etat().liste.into_iter().map(|b| (b.nom, crate::bureaux::cle(b.id.to_u128()))).collect();
        // (Un seul, mais sans mosaïque : on doit pouvoir la remettre.)
        let voir = |l: &[(String, String)], sans: &[String]| l.len() > 1 || l.iter().any(|v| sans.contains(&v.1));
        let (ve, vb) = (voir(&ecrans, &c.mosaique_sans_ecrans), voir(&bureaux, &c.mosaique_sans_bureaux));
        if !ve && !vb {
            return;
        }
        self.section(p, x, y, tr("Où ranger", "Where to tile"));
        self.note(p, x, y, w, tr("Clique pour choisir ou retirer. Ailleurs, les fenêtres restent libres.", "Click to choose or remove. Elsewhere, windows are left alone."));
        let rien = |l: &[(String, String)], sans: &[String]| l.iter().all(|v| sans.contains(&v.1));
        let vide = rien(&ecrans, &c.mosaique_sans_ecrans) || rien(&bureaux, &c.mosaique_sans_bureaux);
        if ve {
            let cases = ecrans.into_iter().map(|(nom, cle)| (nom, !c.mosaique_sans_ecrans.contains(&cle), Act::Set(Box::new(move |c: &mut Config| basculer(&mut c.mosaique_sans_ecrans, &cle))))).collect();
            self.grille(p, x, y, w, tr("Écrans", "Screens"), cases);
        }
        if vb {
            let cases = bureaux.into_iter().map(|(nom, cle)| (nom, !c.mosaique_sans_bureaux.contains(&cle), Act::Set(Box::new(move |c: &mut Config| basculer(&mut c.mosaique_sans_bureaux, &cle))))).collect();
            self.grille(p, x, y, w, tr("Bureaux de Windows", "Windows desktops"), cases);
        }
        if vide {
            self.note(p, x, y, w, tr("Rien n'est choisi : aucune fenêtre n'est rangée.", "Nothing is chosen: no window is tiled."));
        }
    }

    /// Sur quel écran montrer les bureaux, s'il y en a plusieurs.
    fn choix_ecran(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        let ecs = ecrans_nommes();
        if ecs.len() < 2 {
            return;
        }
        let s = self.scale;
        let debranche = !c.bureaux_ecran.is_empty() && c.bureaux_ecran != "*" && !ecs.iter().any(|e| e.1.cle == c.bureaux_ecran);
        let mut cases = vec![(tr("Tous", "All").to_string(), c.bureaux_ecran == "*", "*".to_string())];
        for (nom, e) in ecs {
            let choisi = c.bureaux_ecran == e.cle || (e.principal && (c.bureaux_ecran.is_empty() || debranche));
            cases.push((nom, choisi, if e.principal { String::new() } else { e.cle }));
        }
        let cases = cases.into_iter().map(|(nom, choisi, cle)| (nom, choisi, Act::Set(Box::new(move |c| c.bureaux_ecran = cle.clone())))).collect();
        self.grille(p, x, y, w, tr("Écran", "Screen"), cases);
        self.note(p, x, y, w, tr("Chaque écran montre ses propres fenêtres.", "Each screen shows its own windows."));
        *y += 8.0 * s;
    }

    fn onglet_mosaique(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.option(
            p, x, y, w,
            tr("Ranger les fenêtres en mosaïque", "Tile the windows"),
            tr("Elles se partagent l'écran toutes seules, sans se recouvrir. Quand tu l'arrêtes, elles retournent où elles étaient.", "They share the screen on their own, without overlapping. When you turn it off, they go back where they were."),
            c.mosaique,
            |c| c.mosaique = !c.mosaique,
        );
        self.note(p, x, y, w, tr("Tire une fenêtre par son titre pour la poser ailleurs, ou tire un bord pour changer le partage.", "Drag a window by its title to put it elsewhere, or drag an edge to change how the space is shared."));
        self.option(p, x, y, w, tr("Ouvrir les applis sur l'écran de la souris", "Open apps on the mouse's screen"), tr("Sinon, une appli s'ouvre sur l'écran où tu l'as fermée la dernière fois.", "Otherwise, an app opens on the screen where you last closed it."), c.mosaique_souris, |c| c.mosaique_souris = !c.mosaique_souris);
        self.lieux_mosaique(p, x, y, w, c);
        self.section(p, x, y, tr("Mouvement", "Motion"));
        self.choix(p, x, y, w, tr("Vitesse", "Speed"), &[tr("Aucun", "None"), tr("Vif", "Fast"), "Normal", tr("Doux", "Slow")], &[0, 170, 280, 450], c.mosaique_duree, |c, v| c.mosaique_duree = v);
        if c.mosaique_duree > 0 {
            self.option(p, x, y, w, tr("Léger rebond", "Slight bounce"), tr("Les fenêtres dépassent un peu leur place avant de s'y poser.", "Windows go slightly past their place before settling."), c.mosaique_rebond, |c| c.mosaique_rebond = !c.mosaique_rebond);
        }
        self.section(p, x, y, tr("Apparence", "Appearance"));
        self.slider(p, x, y, w, tr("Écart entre les fenêtres", "Gap between windows"), c.mosaique_ecart, 0, 40, " px", |c, v| c.mosaique_ecart = v);
        self.option(p, x, y, w, tr("Bord de couleur", "Colored edge"), tr("Autour de la fenêtre active, avec la couleur de Windows. (Windows 11)", "Around the active window, with the Windows color. (Windows 11)"), c.mosaique_bord, |c| c.mosaique_bord = !c.mosaique_bord);
        self.section(p, x, y, tr("Applis laissées libres", "Apps left alone"));
        self.note(p, x, y, w, tr("Les boîtes de dialogue, les jeux en plein écran et les applis lancées en administrateur le sont toujours.", "Dialogs, full-screen games and apps run as administrator always are."));
        for app in &c.mosaique_exclues {
            let a = app.clone();
            self.button(p, x, y, &format!("{app}   ×"), Act::Set(Box::new(move |c| c.mosaique_exclues.retain(|x| *x != a))));
        }
        let ouvertes = crate::mosaique::applis();
        if !ouvertes.is_empty() {
            self.label(x, *y, tr("Dans la mosaïque en ce moment. Clique pour en laisser une libre :", "In the tiling now. Click one to leave it alone:"), 12.5, p.text);
            *y += 26.0 * self.scale;
        }
        for app in ouvertes.into_iter().filter(|a| !a.is_empty() && !c.mosaique_exclues.contains(a)) {
            let a = app.clone();
            self.button(p, x, y, &format!("{app}   +"), Act::Set(Box::new(move |c| c.mosaique_exclues.push(a.clone()))));
        }
        self.section(p, x, y, tr("Clavier", "Keyboard"));
        self.button(p, x, y, tr("Voir et changer les raccourcis…", "See and change the shortcuts…"), Act::Tab(onglet::RACCOURCIS));
    }

    fn onglet_perf(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        crate::sysinfo::start_perf();
        let s = self.scale;
        self.section(p, x, y, tr("Où les afficher", "Where to show it"));
        self.option(p, x, y, w, tr("Dans le dock", "In the dock"), tr("Des jauges en cercle, avant la zone de notification.", "Ring gauges, before the notification area."), c.dock_perf, |c| c.dock_perf = !c.dock_perf);
        self.option(p, x, y, w, tr("Dans l'îlot", "In the island"), tr("À côté de l'heure. Un clic ouvre le Gestionnaire des tâches.", "Next to the time. Click it to open Task Manager."), c.ilot_perf, |c| c.ilot_perf = !c.ilot_perf);
        self.button(p, x, y, tr("+ Widget Performances", "+ Performance widget"), Act::Widget(3));
        self.section(p, x, y, tr("Quoi afficher", "What to show"));
        let (gap, bh) = (6.0 * s, 38.0 * s);
        let bw = (w - gap * 3.0) / 4.0;
        for (i, m) in crate::perf::MESURES.into_iter().enumerate() {
            let r = (x + (i % 4) as f32 * (bw + gap), *y + (i / 4) as f32 * (bh + gap), bw, bh);
            let act = Act::Set(Box::new(move |c| crate::perf::basculer(&mut c.perf_mesures, m)));
            self.case(p, r, m.nom(), 12.5, c.perf_mesures.contains(&m), act);
        }
        *y += 2.0 * (bh + gap) + 8.0 * s;
        let mesures = crate::sysinfo::perf();
        let absentes: Vec<&str> = crate::perf::MESURES.iter().filter(|m| mesures.pret && !m.existe(&mesures)).map(|m| m.nom()).collect();
        if !absentes.is_empty() {
            self.label(x, *y, &format!("{} {}", tr("Non disponible sur ce PC :", "Not available on this PC:"), absentes.join(", ")), 12.5, p.text);
            *y += 24.0 * s;
        }
        // D'où vient la température du processeur, ou comment l'obtenir.
        if let Some((_, source)) = crate::capteurs::cpu() {
            self.note(p, x, y, w, &format!("{} {source}.", tr("Température du CPU lue par", "CPU temperature read by")));
        } else if mesures.cpu_temp.is_some() {
            self.note(p, x, y, w, tr("La température du CPU vient de la carte mère. Elle peut différer un peu de celle de la puce.", "The CPU temperature comes from the motherboard. It may differ slightly from the chip's own."));
        } else if mesures.pret {
            self.note(
                p, x, y, w,
                tr(
                    "Ta carte mère ne donne pas la température du CPU à Windows. Ferrisdesk peut la lire si LibreHardwareMonitor est ouvert, avec Options → Remote Web Server → Run coché. Core Temp, HWiNFO (mémoire partagée) et MSI Afterburner marchent aussi.",
                    "Your motherboard does not give the CPU temperature to Windows. Ferrisdesk can read it while LibreHardwareMonitor is open, with Options → Remote Web Server → Run ticked. Core Temp, HWiNFO (shared memory) and MSI Afterburner work too.",
                ),
            );
            self.button(p, x, y, tr("Télécharger LibreHardwareMonitor", "Download LibreHardwareMonitor"), Act::PageCapteurs);
        }
    }

    fn onglet_raccourcis(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.option(
            p, x, y, w,
            tr("Raccourcis clavier", "Keyboard shortcuts"),
            tr("Ils marchent partout, même quand une autre appli est devant.", "They work everywhere, even when another app is in front."),
            c.raccourcis_actifs,
            |c| c.raccourcis_actifs = !c.raccourcis_actifs,
        );
        if !c.raccourcis_actifs {
            return self.note(p, x, y, w, tr("Active-les pour les voir et les changer.", "Turn them on to see and change them."));
        }
        self.note(
            p, x, y, w,
            tr(
                "Pour changer : clique sur une ligne, puis appuie sur les touches. Échap annule, Suppr enlève le raccourci. Si rien ne se passe, Windows ou une autre appli s'en sert déjà.",
                "To change one: click a line, then press the keys. Escape cancels, Delete removes the shortcut. If nothing happens, Windows or another app already uses it.",
            ),
        );
        self.section(p, x, y, tr("Bureau", "Desktop"));
        let desc = tr("Les widgets aussi. Échap ou un clic à côté les remet. Tu peux tirer un fichier vers la fenêtre de derrière.", "Widgets too. Escape or a click beside them puts them back. You can drag a file to the window behind.");
        self.raccourci(p, x, y, w, c, Action::EnclosDevant, desc);
        self.raccourci(p, x, y, w, c, Action::EnclosCacher, tr("Comme un double-clic sur le bureau vide.", "Like a double-click on the empty desktop."));
        self.raccourci(p, x, y, w, c, Action::Rabat, tr("Il passe devant les fenêtres jusqu'à ce que tu le refermes.", "It comes in front of the windows until you close it."));
        self.section(p, x, y, tr("Îlot et dock", "Island and dock"));
        let desc = if c.ilot { tr("Sur l'écran où est la souris. Le même raccourci le referme.", "On the screen where the mouse is. The same shortcut closes it.") } else { tr("L'îlot est désactivé (onglet Îlot).", "The island is off (Island tab).") };
        self.raccourci(p, x, y, w, c, Action::Ilot, desc);
        let desc = if c.ilot && c.ilot_notifs { tr("La liste, dans l'îlot.", "The list, in the island.") } else { tr("Désactivées : « Cloche des notifications », onglet Îlot.", "Off: “Notification bell”, Island tab.") };
        self.raccourci(p, x, y, w, c, Action::Notifs, desc);
        let desc = if c.ilot && c.ilot_presse { tr("Pour chercher et coller ce que tu as copié, sans la souris.", "To search and paste what you copied, without the mouse.") } else { tr("Désactivé : « Historique du presse-papiers », onglet Îlot.", "Off: “Clipboard history”, Island tab.") };
        self.raccourci(p, x, y, w, c, Action::Presse, desc);
        self.raccourci(p, x, y, w, c, Action::Dock, tr("La barre des tâches de Windows revient quand il est masqué.", "The Windows taskbar comes back while it is hidden."));
        self.raccourci(p, x, y, w, c, Action::Applis, tr("Avec la recherche. Sur l'écran où est la souris.", "With the search. On the screen where the mouse is."));
        self.section(p, x, y, "Ferrisdesk");
        self.raccourci(p, x, y, w, c, Action::Reglages, tr("Cette fenêtre.", "This window."));
        self.section(p, x, y, tr("Mosaïque", "Tiling"));
        self.raccourci(p, x, y, w, c, Action::Mosaique, tr("Range les fenêtres, ou les remet où elles étaient.", "Tiles the windows, or puts them back where they were."));
        if c.mosaique {
            for (a, _) in raccourcis::DANS_MOSAIQUE {
                self.raccourci(p, x, y, w, c, a, "");
            }
        } else {
            self.note(p, x, y, w, tr("Les autres raccourcis de la mosaïque s'affichent quand elle est active.", "The other tiling shortcuts appear while it is on."));
        }
        if !c.raccourcis.is_empty() {
            self.button(p, x, y, tr("Remettre les raccourcis d'origine", "Restore the original shortcuts"), Act::RaccourcisOrigine);
        }
    }

    /// Une action et ses touches, à droite. Un clic, puis les touches : c'est changé.
    #[allow(clippy::too_many_arguments)]
    fn raccourci(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config, a: Action, desc: &str) {
        let s = self.scale;
        let touches = a.touches(c);
        let saisie = self.capture.as_ref().filter(|k| k.0 == a).map(|k| (k.1.debut.clone(), k.1.refus));
        let (texte, alerte) = match &saisie {
            Some((debut, refus)) if debut.is_empty() => (tr("Appuie sur les touches…", "Press the keys…").to_string(), *refus),
            Some((debut, refus)) => (format!("{debut}…"), *refus),
            None => (
                touches.map(raccourcis::texte).unwrap_or_else(|| tr("Aucun", "None").into()),
                match touches {
                    Some(_) if a.refuse() => Some(tr("Windows ou une autre appli l'utilise déjà : choisis-en un autre.", "Windows or another app already uses it: pick another one.")),
                    Some(t) if raccourcis::est_altgr(t) => Some(tr("Ctrl + Alt, c'est aussi AltGr : tu ne pourras plus taper le caractère de cette touche.", "Ctrl + Alt is also AltGr: you can no longer type this key's special character.")),
                    _ => None,
                },
            ),
        };
        let fs = 13.0 * s;
        let bw = (self.text.measure(&texte, fs) + 28.0 * s).max(96.0 * s);
        let lignes = self.lignes(alerte.unwrap_or(desc), 12.0 * s, w - bw - 48.0 * s);
        let r = (x, *y, w, (42.0 + 16.0 * lignes.len() as f32) * s);
        let hot = self.hot(r);
        self.card(p, r, hot || saisie.is_some());
        self.label(x + 16.0 * s, *y + 12.0 * s, a.nom(), 14.0, p.text);
        let accent = if p.dark { [255, 150, 110] } else { [190, 50, 0] };
        for (i, l) in lignes.iter().enumerate() {
            self.label(x + 16.0 * s, *y + (32.0 + 16.0 * i as f32) * s, l, 12.0, if alerte.is_some() { accent } else { p.sub });
        }
        // La touche : un cadre, plein pendant qu'on attend.
        let (bh, bx) = (30.0 * s, x + w - bw - 16.0 * s);
        let by = *y + (r.3 - bh) / 2.0;
        let col = if saisie.is_some() {
            self.canvas.fill_round_rect(bx, by, bw, bh, 6.0 * s, p.accent, 0.95);
            [255, 255, 255]
        } else {
            let (t, a) = p.track;
            self.canvas.fill_round_rect(bx, by, bw, bh, 6.0 * s, t, a);
            if touches.is_some() { p.text } else { p.sub }
        };
        let tw = self.text.measure(&texte, fs);
        self.label(bx + (bw - tw) / 2.0, by + (bh - fs * 1.3) / 2.0, &texte, 13.0, col);
        self.hits.push(Hit { r, act: Act::Raccourci(a) });
        *y += r.3 + 10.0 * s;
    }

    /// Arrête d'attendre les touches ; les raccourcis reprennent.
    fn fin_capture(&mut self) {
        if self.capture.take().is_some() {
            raccourcis::suspendre(false);
        }
    }

    /// Une touche enfoncée (ou relâchée) pendant qu'on choisit un raccourci.
    fn touche(&mut self, vk: u32, enfoncee: bool) {
        let Some((a, _)) = self.capture else { return };
        let mods = raccourcis::mods_enfoncees();
        let debut = raccourcis::debut(mods);
        if raccourcis::modificateur(vk) {
            // (Un refus reste affiché quand on relâche les touches.)
            let refus = self.capture.take().and_then(|c| c.1.refus).filter(|_| !enfoncee);
            self.capture = Some((a, Saisie { debut, refus }));
            return;
        }
        // Touche morte, saisie d'un autre alphabet : pas une vraie touche.
        if !enfoncee || matches!(vk, 0xE5 | 0xE7 | 0xFF) {
            return;
        }
        let t = Touches { mods, touche: vk };
        const ECHAP: u32 = 0x1B;
        const RETOUR: u32 = 0x08;
        const SUPPR: u32 = 0x2E;
        match (mods, vk) {
            (0, ECHAP) => {}
            (0, RETOUR | SUPPR) => raccourcis::choisir(a, None),
            _ => {
                if let Some(refus) = raccourcis::deconseillee(t) {
                    self.capture = Some((a, Saisie { debut, refus: Some(refus) }));
                    return;
                }
                raccourcis::choisir(a, Some(t));
            }
        }
        self.fin_capture();
    }

    fn onglet_a_propos(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        let s = self.scale;
        self.label(x, *y, concat!("Ferrisdesk ", env!("CARGO_PKG_VERSION")), 16.0, p.text);
        *y += 28.0 * s;
        self.note(p, x, y, w, tr("Range et personnalise le bureau de Windows. Écrit en Rust.", "Organizes and customizes the Windows desktop. Written in Rust."));
        if magasin::oui() {
            self.note(
                p, x, y, w,
                tr(
                    "Ferrisdesk va en ligne seulement si tu t'en sers, pour la météo, ton agenda ou une recherche web. Le Microsoft Store s'occupe de ses mises à jour.",
                    "Ferrisdesk goes online only if you use them: the weather, your calendar or a web search. The Microsoft Store takes care of its updates.",
                ),
            );
            self.note(
                p, x, y, w,
                tr(
                    "Tes fichiers des enclos et du rabat sont dans le dossier « Ferrisdesk » de ton dossier personnel. Ils y restent si tu désinstalles l'appli.",
                    "The files in your pens and under the flap are in the “Ferrisdesk” folder of your user folder. They stay there if you uninstall the app.",
                ),
            );
            return self.button(p, x, y, tr("Chercher dans le Microsoft Store", "Check in the Microsoft Store"), Act::MajStore);
        }
        self.note(
            p, x, y, w,
            tr(
                "Ferrisdesk va en ligne pour chercher ses mises à jour et, si tu t'en sers, pour la météo, ton agenda et les mises à jour de tes applis.",
                "Ferrisdesk goes online to look for its own updates and, if you use them, for the weather, your calendar and your app updates.",
            ),
        );
        self.section(p, x, y, tr("Mises à jour de Ferrisdesk", "Ferrisdesk updates"));
        self.option(
            p, x, y, w,
            tr("Chercher automatiquement", "Check automatically"),
            tr("Au démarrage puis toutes les 6 heures, sur GitHub. Rien ne s'installe sans ton clic.", "At startup, then every 6 hours, on GitHub. Nothing is installed without your click."),
            c.maj_auto,
            |c| c.maj_auto = !c.maj_auto,
        );
        use crate::update::Etat;
        let etat = crate::update::etat();
        let (msg, col) = match &etat {
            Etat::Inconnu => (String::new(), p.sub),
            Etat::Verification => (tr("Recherche en cours…", "Checking…").to_string(), p.sub),
            Etat::AJour => (tr("Tu as la dernière version.", "You have the latest version.").to_string(), p.sub),
            Etat::Disponible(r) => (format!("{} {} {}", tr("La version", "Version"), r.version, tr("est disponible.", "is available.")), p.accent),
            Etat::Telechargement => (tr("Téléchargement et installation…", "Downloading and installing…").to_string(), p.sub),
            Etat::Installee(_) => (tr("Installée : redémarrage…", "Installed: restarting…").to_string(), p.accent),
            Etat::Erreur(m) => (m.clone(), p.sub),
        };
        if !msg.is_empty() {
            self.label(x, *y, &msg, 13.0, col);
            *y += 30.0 * s;
        }
        match &etat {
            Etat::Disponible(r) => {
                let t = if r.installable() { format!("{} {}", tr("Installer la version", "Install version"), r.version) } else { tr("Ouvrir la page de téléchargement", "Open the download page").to_string() };
                self.button(p, x, y, &t, Act::MajInstaller);
                self.button(p, x, y, tr("Voir les nouveautés", "See what's new"), Act::MajPage);
            }
            Etat::Verification | Etat::Telechargement | Etat::Installee(_) => {}
            _ => self.button(p, x, y, tr("Chercher maintenant", "Check now"), Act::MajVerifier),
        }
    }

    /// « Masquer automatiquement », pour l'îlot et pour le dock.
    #[allow(clippy::too_many_arguments)]
    fn masquer(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, auto: bool, max: bool, desc: &str, f_auto: fn(&mut Config), f_max: fn(&mut Config)) {
        self.option(p, x, y, w, tr("Masquer automatiquement", "Hide automatically"), desc, auto, f_auto);
        if auto {
            let desc = tr("Sinon il est toujours masqué. Chaque écran est regardé à part.", "Otherwise it is always hidden. Each screen is checked on its own.");
            self.option(p, x, y, w, tr("Seulement si une fenêtre est maximisée", "Only when a window is maximized"), desc, max, f_max);
        }
    }

    fn transparence(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, v: u32, poser: fn(&mut Config, u32)) {
        self.slider(p, x, y, w, tr("Transparence", "Transparency"), v, 0, 100, "%", poser);
        self.note(p, x, y, w, tr("L'opacité règle la force de la couleur. La transparence efface tout le fond, verre compris.", "Opacity sets how strong the color is. Transparency fades the whole background, glass included."));
    }

    fn effet(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, actuel: Effet, poser: fn(&mut Config, Effet)) {
        const EFFETS: [Effet; 4] = [Effet::VerreDepoli, Effet::VerreTransparent, Effet::Flou, Effet::Teinte];
        self.choix(p, x, y, w, tr("Effet", "Effect"), &[tr("Verre dépoli", "Frosted glass"), tr("Verre clair", "Clear glass"), "Mica", tr("Plein", "Solid")], &EFFETS, actuel, poser);
    }

    /// Titre d'un groupe d'options.
    fn section(&mut self, p: &Pal, x: f32, y: &mut f32, t: &str) {
        *y += 10.0 * self.scale;
        self.label(x, *y, t, 16.0, p.text);
        *y += 32.0 * self.scale;
    }

    /// Coupe un texte en lignes, entre les mots.
    fn lignes(&mut self, t: &str, px: f32, max: f32) -> Vec<String> {
        let mut l = vec![String::new()];
        for mot in t.split(' ') {
            let n = l.len() - 1;
            let essai = if l[n].is_empty() { mot.to_string() } else { format!("{} {mot}", l[n]) };
            if self.text.measure(&essai, px) > max && !l[n].is_empty() {
                l.push(mot.to_string());
            } else {
                l[n] = essai;
            }
        }
        l
    }

    /// Petit texte d'explication, sur autant de lignes qu'il faut.
    fn note(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, t: &str) {
        for l in self.lignes(t, 12.0 * self.scale, w) {
            self.label(x, *y, &l, 12.0, p.sub);
            *y += 17.0 * self.scale;
        }
        *y += 9.0 * self.scale;
    }

    fn toggle_rabat(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.toggle(
            p,
            x,
            y,
            w,
            if self.tab == ACCUEIL { tr("Rabat", "Flap") } else { tr("Afficher le rabat", "Show the flap") },
            tr("Un coin du bureau qui se replie, pour ranger des fichiers dessous.", "A corner of the desktop that folds back, to keep files under it."),
            c.rabat,
            Act::Set(Box::new(|c| c.rabat = !c.rabat)),
        );
    }

    /// La fenêtre d'accueil : l'essentiel, et rien d'inattendu sans l'avoir choisi.
    fn accueil(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        let s = self.scale;
        let all = |_: i32, _: i32| true;
        if let Some(i) = unsafe { stash::icon_to_image(stash::app_icon(false)) } {
            self.canvas.draw_image(&i, x as i32, *y as i32, (56.0 * s) as i32, 1.0, &all);
        }
        self.label(x + 72.0 * s, *y, tr("Bienvenue dans Ferrisdesk", "Welcome to Ferrisdesk"), 26.0, p.text);
        let sous = tr("Choisis ce que tu veux : tout s'applique aussitôt, et se change plus tard dans les réglages.", "Pick what you want: it applies right away, and you can change it later in the settings.");
        self.label(x + 72.0 * s, *y + 35.0 * s, sous, 12.5, p.sub);
        *y += 76.0 * s;
        self.toggle_rabat(p, x, y, w, c);
        self.toggle(
            p,
            x,
            y,
            w,
            tr("Îlot", "Island"),
            tr("En haut de l'écran : heure, musique, notifications, minuteur, applis.", "At the top of the screen: time, music, notifications, timer, apps."),
            c.ilot,
            Act::Set(Box::new(|c| c.ilot = !c.ilot)),
        );
        self.toggle(
            p,
            x,
            y,
            w,
            "Dock",
            tr("En bas de l'écran : tes applis gardées et celles qui sont ouvertes.", "At the bottom of the screen: the apps you keep and the open ones."),
            c.dock,
            Act::Set(Box::new(|c| c.dock = !c.dock)),
        );
        if c.dock {
            self.toggle(
                p,
                x,
                y,
                w,
                tr("Le dock remplace la barre des tâches", "The dock replaces the taskbar"),
                tr("Celle de Windows est cachée, et revient quand Ferrisdesk se ferme.", "The Windows one is hidden, and comes back when Ferrisdesk closes."),
                c.dock_barre,
                Act::Set(Box::new(|c| c.dock_barre = !c.dock_barre)),
            );
            if reprise::proposee(c) {
                self.toggle(
                    p,
                    x,
                    y,
                    w,
                    tr("Reprendre les applis de la barre des tâches", "Bring over the taskbar apps"),
                    tr("Celles que tu y as épinglées, dans le même ordre.", "The ones you pinned there, in the same order."),
                    !c.dock_repris.is_empty(),
                    Act::Reprise,
                );
            }
        }
        let auto = stash::autostart_enabled();
        self.toggle(p, x, y, w, tr("Démarrer avec Windows", "Start with Windows"), tr("Ferrisdesk se lance à l'ouverture de session.", "Ferrisdesk starts when you sign in."), auto, Act::Autostart(!auto));
        self.toggle(
            p,
            x,
            y,
            w,
            tr("Double-clic pour vider le bureau", "Double-click to clear the desktop"),
            tr("Sur le bureau vide : cache les icônes, un autre double-clic les ramène.", "On the empty desktop: hides the icons, another double-click brings them back."),
            c.enclos_double_clic,
            Act::Set(Box::new(|c| c.enclos_double_clic = !c.enclos_double_clic)),
        );
        if c.ilot {
            self.toggle(
                p,
                x,
                y,
                w,
                tr("Historique du presse-papiers", "Clipboard history"),
                tr("Garde ce que tu copies, mots de passe compris. Rien n'est envoyé.", "Keeps what you copy, passwords included. Nothing is sent."),
                c.ilot_presse,
                Act::Set(Box::new(|c| c.ilot_presse = !c.ilot_presse)),
            );
        }
        let t = tr("C'est parti", "Get started");
        let r = (x + w - 150.0 * s, *y + 2.0 * s, 150.0 * s, 40.0 * s);
        let hot = self.hot(r);
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * s, p.accent, if hot { 1.0 } else { 0.9 });
        let tw = self.text.measure(t, 14.0 * s);
        self.text.draw(&mut self.canvas, r.0 + (r.2 - tw) / 2.0, r.1 + 10.0 * s, t, 14.0 * s, [255, 255, 255], 1.0, &all);
        self.hits.push(Hit { r, act: Act::AccueilFini });
        // Après une réinstallation : tout retrouver d'un coup.
        let t = tr("J'ai une sauvegarde…", "I have a backup…");
        let tw = self.text.measure(t, 13.0 * s);
        let r = (r.0 - tw - 46.0 * s, r.1, tw + 34.0 * s, r.3);
        let hot = self.hot(r);
        self.card(p, r, hot);
        self.text.draw(&mut self.canvas, r.0 + 17.0 * s, r.1 + 11.0 * s, t, 13.0 * s, p.text, 1.0, &all);
        self.hits.push(Hit { r, act: Act::Sauvegarde(RESTAURER) });
        self.label(x, *y + 5.0 * s, tr("Les réglages : clique sur l'icône de Ferrisdesk,", "Settings: click the Ferrisdesk icon,"), 12.0, p.sub);
        self.label(x, *y + 21.0 * s, tr("près de l'horloge de Windows.", "near the Windows clock."), 12.0, p.sub);
        *y += 44.0 * s;
    }

    fn card(&mut self, p: &Pal, r: (f32, f32, f32, f32), hot: bool) {
        let (c, a) = if hot { p.card_hot } else { p.card };
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * self.scale, c, a);
    }

    /// Choix de la couleur du fond : les mêmes pastilles partout. `actuelle` : `None` si les
    /// enclos (ou les widgets) n'ont pas tous la même.
    fn couleurs(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, actuelle: Option<Couleur>, note: &str, act: impl Fn(usize, Couleur) -> Act) {
        let s = self.scale;
        self.label(x, *y, tr("Couleur", "Color"), 14.0, p.text);
        let y_nom = *y;
        *y += 26.0 * s;
        let (pas, d) = (42.0 * s, 28.0 * s);
        let mut montree = actuelle;
        for (i, c) in COULEURS.into_iter().enumerate() {
            let r = (x + i as f32 * pas, *y, pas, 38.0 * s);
            let (cx, cy) = (r.0 + 3.0 * s + d / 2.0, r.1 + r.3 / 2.0);
            let rond = |k: &mut Canvas, d: f32, rgb, a| k.fill_round_rect(cx - d / 2.0, cy - d / 2.0, d, d, d / 2.0, rgb, a);
            if actuelle == Some(c) {
                rond(&mut self.canvas, d + 6.0 * s, p.accent, 1.0);
                rond(&mut self.canvas, d + 2.0 * s, p.solid, 1.0);
            }
            if self.hot(r) {
                montree = Some(c);
            }
            // Un liseré : le noir se perdrait sur un fond sombre, le blanc sur un fond clair.
            let lisere = if self.hot(r) { 0.7 } else { 0.35 };
            rond(&mut self.canvas, d, p.text, lisere);
            rond(&mut self.canvas, d - 2.0 * s, c.rgb(), 1.0);
            self.hits.push(Hit { r, act: act(i, c) });
        }
        let nom = montree.map(Couleur::nom).unwrap_or(tr("Plusieurs", "Mixed"));
        let lw = self.text.measure(nom, 13.0 * s);
        self.label(x + w - lw, y_nom + 1.0 * s, nom, 13.0, p.sub);
        *y += 44.0 * s;
        if note.is_empty() {
            *y += 10.0 * s;
        } else {
            self.note(p, x, y, w, note);
            *y += 6.0 * s;
        }
    }

    /// Un choix parmi `valeurs`, en boutons côte à côte.
    #[allow(clippy::too_many_arguments)]
    fn choix<T: Copy + PartialEq + 'static>(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, noms: &[&str], valeurs: &[T], actuelle: T, poser: fn(&mut Config, T)) {
        let s = self.scale;
        *y += 6.0 * s;
        self.label(x, *y, label, 14.0, p.text);
        *y += 26.0 * s;
        let gap = 6.0 * s;
        let bw = (w - gap * (noms.len() as f32 - 1.0)) / noms.len() as f32;
        for (i, (nom, v)) in noms.iter().zip(valeurs.iter().copied()).enumerate() {
            let r = (x + i as f32 * (bw + gap), *y, bw, 38.0 * s);
            self.case(p, r, nom, 13.0, v == actuelle, Act::Set(Box::new(move |c| poser(c, v))));
        }
        *y += 38.0 * s + 16.0 * s;
    }

    /// Un bouton à deux états : choisi ou non.
    fn case(&mut self, p: &Pal, r: (f32, f32, f32, f32), nom: &str, px: f32, choisi: bool, act: Act) {
        let s = self.scale;
        if choisi {
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * s, p.accent, 0.95);
        } else {
            let hot = self.hot(r);
            self.card(p, r, hot);
        }
        let tw = self.text.measure(nom, px * s);
        self.label(r.0 + (r.2 - tw) / 2.0, r.1 + (r.3 - px * 1.3 * s) / 2.0, nom, px, if choisi { [255, 255, 255] } else { p.text });
        self.hits.push(Hit { r, act });
    }

    /// Une option à cocher qui change un réglage.
    #[allow(clippy::too_many_arguments)]
    fn option(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, desc: &str, on: bool, f: fn(&mut Config)) {
        self.toggle(p, x, y, w, label, desc, on, Act::Set(Box::new(f)));
    }

    fn toggle(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, desc: &str, on: bool, act: Act) {
        let s = self.scale;
        let lignes = self.lignes(desc, 12.0 * s, w - 92.0 * s);
        let r = (x, *y, w, (42.0 + 16.0 * lignes.len() as f32) * s);
        let hot = self.hot(r);
        self.card(p, r, hot);
        self.label(x + 16.0 * s, *y + 12.0 * s, label, 14.0, p.text);
        for (i, l) in lignes.iter().enumerate() {
            self.label(x + 16.0 * s, *y + (32.0 + 16.0 * i as f32) * s, l, 12.0, p.sub);
        }
        // Interrupteur
        let (sw, sh) = (44.0 * s, 22.0 * s);
        let sx = x + w - sw - 16.0 * s;
        let sy = *y + (r.3 - sh) / 2.0;
        if on {
            self.canvas.fill_round_rect(sx, sy, sw, sh, sh / 2.0, p.accent, 1.0);
        } else {
            let (c, a) = p.track;
            self.canvas.fill_round_rect(sx, sy, sw, sh, sh / 2.0, c, a + 0.1);
        }
        let k = sh - 8.0 * s;
        let kx = if on { sx + sw - k - 4.0 * s } else { sx + 4.0 * s };
        let knob = if on || p.dark { [255, 255, 255] } else { [70, 70, 78] };
        self.canvas.fill_round_rect(kx, sy + 4.0 * s, k, k, k / 2.0, knob, 1.0);
        self.hits.push(Hit { r, act });
        // L'accueil est plus serré : tout doit se voir sans défiler.
        *y += r.3 + if self.tab == ACCUEIL { 5.0 } else { 10.0 } * s;
    }

    #[allow(clippy::too_many_arguments)]
    fn slider(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, v: u32, min: u32, max: u32, unit: &str, set: fn(&mut Config, u32)) {
        let s = self.scale;
        let r = (x, *y, w, 74.0 * s);
        let hot = self.hot(r) || self.drag.is_some_and(|d| self.hits.len() == d);
        self.card(p, r, hot);
        self.label(x + 16.0 * s, *y + 12.0 * s, label, 14.0, p.text);
        let val = if unit == "%" { format!("{v} %") } else { format!("{v} {unit}") };
        let fs = 13.0 * s;
        let tw = self.text.measure(&val, fs);
        let all = |_: i32, _: i32| true;
        self.text.draw(&mut self.canvas, x + w - 16.0 * s - tw, *y + 13.0 * s, &val, fs, p.sub, 1.0, &all);
        // Piste et poignée
        let tx = x + 16.0 * s;
        let tw = w - 32.0 * s;
        let ty = *y + 50.0 * s;
        let t = (v - min) as f32 / (max - min) as f32;
        let (c, a) = p.track;
        self.canvas.fill_round_rect(tx, ty - 2.0 * s, tw, 4.0 * s, 2.0 * s, c, a);
        self.canvas.fill_round_rect(tx, ty - 2.0 * s, tw * t, 4.0 * s, 2.0 * s, p.accent, 1.0);
        let kr = 9.0 * s;
        self.canvas.fill_round_rect(tx + tw * t - kr, ty - kr, kr * 2.0, kr * 2.0, kr, [255, 255, 255], 1.0);
        self.canvas.fill_round_rect(tx + tw * t - kr * 0.5, ty - kr * 0.5, kr, kr, kr * 0.5, p.accent, 1.0);
        // La zone cliquable est la piste (élargie), pour que la valeur suive la souris.
        self.hits.push(Hit { r: (tx, *y, tw, r.3), act: Act::Slider { min, max, set } });
        *y += r.3 + 10.0 * s;
    }

    /// Plusieurs boutons côte à côte.
    fn button_row(&mut self, p: &Pal, x: f32, y: &mut f32, list: Vec<(&str, Act)>) {
        let s = self.scale;
        let mut bx = x;
        let y0 = *y;
        for (label, act) in list {
            let mut yy = y0;
            let fs = 13.0 * s;
            let tw = self.text.measure(label, fs);
            self.button(p, bx, &mut yy, label, act);
            bx += tw + 36.0 * s + 8.0 * s;
        }
        *y = y0 + 36.0 * s + 14.0 * s;
    }

    /// Champ de la ville, dessiné et tapé ici même, avec son bouton Chercher.
    fn champ_ville(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, ville: &str) {
        let s = self.scale;
        self.label(x, *y, tr("Ville", "City"), 14.0, p.text);
        *y += 26.0 * s;
        let chercher = tr("Chercher", "Search");
        let bw = self.text.measure(chercher, 13.0 * s) + 32.0 * s;
        let r = (x, *y, w - bw - 10.0 * s, 36.0 * s);
        let actif = self.saisie.is_some();
        let hot = self.hot(r);
        self.card(p, r, hot || actif);
        let all = |_: i32, _: i32| true;
        let (txt, col) = match &self.saisie {
            Some(t) if t.is_empty() => (tr("Tape ta ville, puis Entrée", "Type your city, then Enter").to_string(), p.sub),
            Some(t) => {
                // Trop long : on garde la fin, là où on écrit.
                let mut t: Vec<char> = t.chars().collect();
                while t.len() > 1 && self.text.measure(&t.iter().collect::<String>(), 13.0 * s) > r.2 - 28.0 * s {
                    t.remove(0);
                }
                (t.into_iter().collect(), p.text)
            }
            None if ville.is_empty() => (tr("Clique pour choisir ta ville", "Click to choose your city").to_string(), p.sub),
            None => (ville.to_string(), p.text),
        };
        self.text.draw(&mut self.canvas, x + 12.0 * s, *y + 9.0 * s, &txt, 13.0 * s, col, 1.0, &all);
        if actif {
            let fin = if self.saisie.as_ref().is_some_and(|t| !t.is_empty()) { self.text.measure(&txt, 13.0 * s) } else { -3.0 * s };
            self.canvas.fill_round_rect(x + 13.0 * s + fin, *y + 9.0 * s, 1.5 * s, 18.0 * s, 0.0, p.accent, 1.0);
            self.canvas.fill_round_rect(r.0 + 4.0 * s, r.1 + r.3 - 2.0 * s, r.2 - 8.0 * s, 2.0 * s, 1.0 * s, p.accent, 1.0);
        }
        self.hits.push(Hit { r, act: Act::City });
        let b = (x + w - bw, *y, bw, 36.0 * s);
        let hot = self.hot(b);
        self.card(p, b, hot);
        self.text.draw(&mut self.canvas, b.0 + 16.0 * s, *y + 9.0 * s, chercher, 13.0 * s, p.text, 1.0, &all);
        self.hits.push(Hit { r: b, act: Act::ChercherVille });
        if std::mem::take(&mut self.viser_ville) {
            self.scroll = (self.scroll + *y - 160.0 * s).max(0.0);
            self.saisie = Some(String::new());
            unsafe {
                // (Pas InvalidateRect : on est pendant WM_PAINT, EndPaint l'annulerait.)
                let _ = PostMessageW(self.hwnd, WM_REDESSINER, WPARAM(0), LPARAM(0));
            }
        }
        *y += r.3 + 10.0 * s;
        let st = crate::sysinfo::meteo_status().lock().map(|s| s.clone()).unwrap_or_default();
        if !st.is_empty() {
            self.label(x, *y, &st, 12.0, p.sub);
            *y += 24.0 * s;
        }
        // Les autres villes du même nom.
        let villes = crate::sysinfo::villes().lock().map(|v| v.clone()).unwrap_or_default();
        if villes.len() > 1 {
            self.label(x, *y, tr("Ce n'est pas la bonne ? Choisis la tienne :", "Not the right one? Pick yours:"), 12.0, p.sub);
            *y += 22.0 * s;
            for v in villes {
                let r = (x, *y, w, 30.0 * s);
                let hot = self.hot(r);
                self.card(p, r, hot || v.nom == ville);
                let col = if v.nom == ville { p.accent } else { p.text };
                self.text.draw(&mut self.canvas, x + 12.0 * s, *y + 6.0 * s, &v.nom, 12.5 * s, col, 1.0, &all);
                self.hits.push(Hit { r, act: Act::VilleChoix(v) });
                *y += r.3 + 4.0 * s;
            }
        }
        *y += 4.0 * s;
    }

    /// Une touche tapée (WM_CHAR) dans le champ de la ville ; `presse` : texte à coller.
    fn taper(&mut self, code: u32, presse: Option<String>) {
        let Some(t) = &mut self.saisie else { return };
        match code {
            8 => {
                t.pop();
            }
            13 => self.chercher_ville(),
            27 => self.saisie = None,
            22 => t.extend(presse.unwrap_or_default().chars().filter(|c| !c.is_control()).take(80)),
            _ if t.chars().count() < 80 => t.extend(char::from_u32(code).filter(|c| !c.is_control())),
            _ => {}
        }
    }

    fn chercher_ville(&mut self) {
        if let Some(t) = self.saisie.take().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
            crate::sysinfo::set_city(t, main, crate::widgets::WM_AGENDA);
        }
    }

    fn button(&mut self, p: &Pal, x: f32, y: &mut f32, label: &str, act: Act) {
        let s = self.scale;
        let fs = 13.0 * s;
        let tw = self.text.measure(label, fs);
        let r = (x, *y, tw + 36.0 * s, 36.0 * s);
        let hot = self.hot(r);
        self.card(p, r, hot);
        let all = |_: i32, _: i32| true;
        self.text.draw(&mut self.canvas, x + 18.0 * s, *y + (r.3 - fs * 1.3) / 2.0, label, fs, p.text, 1.0, &all);
        self.hits.push(Hit { r, act });
        *y += r.3 + 14.0 * s;
    }

    // --- souris -------------------------------------------------------------

    fn hit_at(&self, x: f32, y: f32) -> Option<usize> {
        self.hits.iter().position(|h| x >= h.r.0 && x < h.r.0 + h.r.2 && y >= h.r.1 && y < h.r.1 + h.r.3)
    }

    /// Applique l'action `i`. Renvoie vrai si un réglage a changé.
    fn activate(&mut self, i: usize, mx: f32) -> bool {
        if !matches!(self.hits.get(i).map(|h| &h.act), Some(Act::Slider { .. })) {
            self.fin_capture();
        }
        let Some(h) = self.hits.get(i) else { return false };
        match &h.act {
            Act::Tab(t) => {
                self.tab = *t;
                self.scroll = 0.0;
                self.saisie = None;
                self.avis = None;
                false
            }
            Act::Set(f) => {
                config::update(|c| f(c));
                true
            }
            Act::Slider { min, max, set } => {
                let t = ((mx - h.r.0) / h.r.2).clamp(0.0, 1.0);
                // Pas de 1 pour les petites plages (minutes, %), de 2 pour les pixels.
                let step = if *max - *min <= 100 { 1.0 } else { 2.0 };
                let v = *min + (((*max - *min) as f32 * t / step).round() * step) as u32;
                let set = *set;
                config::update(|c| set(c, v));
                true
            }
            Act::Autostart(on) => {
                stash::set_autostart(*on);
                false
            }
            Act::Reprise => {
                reprise::basculer();
                true
            }
            Act::Raccourci(a) => {
                self.capture = Some((*a, Saisie::default()));
                raccourcis::suspendre(true);
                false
            }
            Act::RaccourcisOrigine => {
                config::update(|c| c.raccourcis.clear());
                raccourcis::appliquer();
                false
            }
            Act::OpenStash => {
                stash::open(&stash::stash_dir());
                false
            }
            Act::AccueilFini => {
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                false
            }
            Act::Reset => {
                // Hors de cet emprunt : la question ouvre une fenêtre.
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_REMETTRE, WPARAM(0), LPARAM(0));
                }
                false
            }
            Act::Sauvegarde(quoi) => {
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_SAUVEGARDE, WPARAM(*quoi), LPARAM(0));
                }
                false
            }
            Act::DossierDock => {
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_DOSSIER_DOCK, WPARAM(0), LPARAM(0));
                }
                false
            }
            Act::City => {
                self.saisie.get_or_insert_with(String::new);
                false
            }
            Act::ChercherVille => {
                if self.saisie.is_none() {
                    self.saisie = Some(String::new());
                } else {
                    self.chercher_ville();
                }
                false
            }
            Act::VilleChoix(v) => {
                let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
                crate::sysinfo::choisir_ville(v.clone(), main, crate::widgets::WM_AGENDA);
                self.saisie = None;
                false
            }
            Act::MajVerifier => {
                let h = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
                crate::update::verifier(h, false);
                false
            }
            Act::MajInstaller => {
                let h = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
                crate::update::installer(h);
                false
            }
            Act::MajStore => {
                crate::extras::open_uri(w!("ms-windows-store://downloadsandupdates"));
                false
            }
            Act::MajPage => {
                crate::update::ouvrir_page();
                false
            }
            Act::PageCapteurs => {
                crate::extras::run(crate::capteurs::PAGE_LHM);
                false
            }
            Act::Widget(kind) => {
                let h = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
                unsafe {
                    let _ = PostMessageW(h, crate::widgets::WM_WIDGET_CMD, WPARAM(*kind), LPARAM(0));
                }
                false
            }
            Act::Enclos(cmd) => {
                // Exécutée hors de cette fenêtre (une boîte de dialogue peut s'ouvrir).
                let h = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
                unsafe {
                    let _ = PostMessageW(h, enclos::WM_ENCLOS_CMD, WPARAM(*cmd), LPARAM(0));
                }
                false
            }
        }
    }
}

fn changed(hwnd: HWND) {
    notify_main();
    unsafe {
        // Le thème et la langue changent aussi la fenêtre elle-même.
        with_ui(|u| u.glass = apply_backdrop(hwnd));
        let t = wide(&title());
        let _ = SetWindowTextW(hwnd, PCWSTR(t.as_ptr()));
    }
}

/// Les boutons de la sauvegarde. Hors de tout emprunt : ils ouvrent des fenêtres.
fn sauvegarde_demandee(hwnd: HWND, quoi: usize) {
    let dire = |t: &str| unsafe {
        let m = wide(t);
        MessageBoxW(hwnd, PCWSTR(m.as_ptr()), w!("Ferrisdesk"), MB_OK | MB_ICONWARNING);
    };
    let sorte = tr("Sauvegarde de Ferrisdesk", "Ferrisdesk backup");
    if quoi == SAUVER {
        let titre = tr("Enregistrer la sauvegarde", "Save the backup");
        let Some(f) = stash::pick_save(hwnd, titre, sorte, "json", &sauvegarde::nom_propose()) else { return };
        if !Sauvegarde::creer().enregistrer(&f) {
            return dire(tr("La sauvegarde n'a pas pu être enregistrée à cet endroit.", "The backup could not be saved there."));
        }
        let nom = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let t = format!(
            "{} {nom}. {}",
            tr("Sauvegarde enregistrée :", "Backup saved:"),
            tr("Garde-la pour toi : elle contient aussi ta ville, le lien de ton agenda et le texte de tes mémos.", "Keep it to yourself: it also holds your city, your calendar link and the text of your memos."),
        );
        with_ui(|u| (u.avis, u.viser_avis) = (Some(t), true));
        return refresh();
    }
    let s = if quoi == REVENIR {
        sauvegarde::avant().ok_or_else(|| tr("L'état d'avant n'est plus là.", "The previous state is gone.").to_string())
    } else {
        let Some(f) = stash::pick_file(hwnd, tr("Restaurer une sauvegarde", "Restore a backup"), sorte, "*.json") else { return };
        Sauvegarde::lire(&f)
    };
    let s = match s {
        Ok(s) => s,
        Err(e) => return dire(&e),
    };
    let q = format!(
        "{} {} ?\n\n{}{}.\n\n{}\n\n{}",
        if quoi == REVENIR { tr("Revenir à l'état du", "Go back to the state of") } else { tr("Restaurer la sauvegarde du", "Restore the backup of") },
        s.date(),
        tr("Contenu : tes réglages, ", "Contents: your settings, "),
        s.resume(),
        tr(
            "Ils remplacent ceux que tu as maintenant. Tes fichiers restent : ceux qui n'ont plus d'enclos reviennent sur le bureau.",
            "They replace the ones you have now. Your files stay: those left without a pen go back to the desktop.",
        ),
        tr("Ferrisdesk redémarre. Tu pourras revenir en arrière au même endroit.", "Ferrisdesk restarts. You can undo this from the same place."),
    );
    let q = wide(&q);
    unsafe {
        if MessageBoxW(hwnd, PCWSTR(q.as_ptr()), w!("Ferrisdesk"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) != IDYES {
            return;
        }
    }
    if let Err(e) = sauvegarde::restaurer(&s, HWND(MAIN.load(Ordering::Relaxed) as *mut c_void)) {
        dire(&e);
    }
}

fn mouse(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_REDESSINER => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_REMETTRE => {
                let q = wide(tr(
                    "Remettre les réglages par défaut ?\n\nTes enclos, tes widgets, tes fichiers et tes applis gardées ne changent pas.",
                    "Reset all settings?\n\nYour pens, widgets, files and kept apps do not change.",
                ));
                if MessageBoxW(hwnd, PCWSTR(q.as_ptr()), w!("Ferrisdesk"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
                    config::reset();
                    changed(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_DOSSIER_DOCK => {
                crate::dock::ajouter_dossier(hwnd);
                LRESULT(0)
            }
            WM_SAUVEGARDE => {
                sauvegarde_demandee(hwnd, wp.0);
                LRESULT(0)
            }
            // Choix d'un raccourci : toutes les touches vont à lui, même Alt + F4.
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP if with_ui(|u| u.capture.is_some()) == Some(true) => {
                with_ui(|u| u.touche(wp.0 as u32, matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN)));
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            // Les restes d'une combinaison avec Alt : ni bip, ni menu de la fenêtre.
            WM_SYSCHAR | WM_SYSKEYUP if with_ui(|u| u.tab) == Some(onglet::RACCOURCIS) => LRESULT(0),
            WM_KILLFOCUS => {
                with_ui(|u| u.fin_capture());
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            // Saisie de la ville.
            WM_CHAR => {
                let presse = if wp.0 == 22 { crate::extras::clipboard_text(hwnd) } else { None };
                with_ui(|u| u.taper(wp.0 as u32, presse));
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_ui(|u| u.paint());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                fit_to_dpi(hwnd, (wp.0 & 0xFFFF) as u32, Some(r));
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
                // Mode clair/sombre ou couleur d'accent de Windows changés.
                with_ui(|u| u.glass = apply_backdrop(hwnd));
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse(lp);
                let redraw = with_ui(|u| {
                    if let Some(d) = u.drag {
                        return u.activate(d, x);
                    }
                    let h = u.hit_at(x, y);
                    if h != u.hover {
                        u.hover = h;
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    false
                });
                if redraw == Some(true) {
                    notify_main();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE_ => {
                with_ui(|u| u.hover = None);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse(lp);
                let r = with_ui(|u| {
                    let i = u.hit_at(x, y)?;
                    if matches!(u.hits[i].act, Act::Slider { .. }) {
                        u.drag = Some(i);
                        SetCapture(hwnd);
                    }
                    Some(u.activate(i, x))
                })
                .flatten();
                if r == Some(true) {
                    changed(hwnd);
                }
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
                with_ui(|u| {
                    let max = (u.content_h - u.canvas.h as f32 + 24.0 * u.scale).max(0.0);
                    u.scroll = (u.scroll - delta / 120.0 * 60.0 * u.scale).clamp(0.0, max);
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                with_ui(|u| u.drag = None);
                let _ = ReleaseCapture();
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DESTROY => {
                // Fermée par la croix ou par le bouton : l'accueil ne revient plus.
                if with_ui(|u| u.tab) == Some(ACCUEIL) {
                    config::update(|c| {
                        c.accueil_fait = true;
                        c.dock_repris.clear();
                    });
                }
                with_ui(|u| u.fin_capture());
                UI.with(|u| {
                    if let Ok(mut g) = u.try_borrow_mut() {
                        *g = None;
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

const WM_MOUSELEAVE_: u32 = 0x02A3;

/// Les écrans et leur nom, dans l'ordre où ils sont posés, de gauche à droite.
fn ecrans_nommes() -> Vec<(String, crate::ecrans::Ecran)> {
    let mut ecs = crate::ecrans::tous();
    ecs.sort_by_key(|e| (e.rect.left, e.rect.top));
    let nommer = |(i, e): (usize, crate::ecrans::Ecran)| {
        let taille = format!("{} × {}", e.rect.right - e.rect.left, e.rect.bottom - e.rect.top);
        let nom = if e.principal { format!("{} ({taille})", tr("Principal", "Main")) } else { format!("{} {} ({taille})", tr("Écran", "Screen"), i + 1) };
        (nom, e)
    };
    ecs.into_iter().enumerate().map(nommer).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La fenêtre, sans fenêtre : pour dessiner et cliquer hors écran.
    fn essai(tab: usize) -> Ui {
        Ui {
            hwnd: HWND::default(),
            scale: 1.0,
            glass: false,
            canvas: Canvas::new(W as i32, H as i32),
            surface: unsafe { Surface::new(1, 1) },
            text: Text::new(),
            tab,
            hits: Vec::new(),
            hover: None,
            drag: None,
            scroll: 0.0,
            content_h: 0.0,
            saisie: None,
            viser_ville: false,
            capture: None,
            retour: None,
            avis: None,
            viser_avis: false,
        }
    }

    /// Dessine chaque onglet hors écran :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_reglages -- --ignored`
    #[test]
    #[ignore]
    fn rendu_reglages() {
        crate::sysinfo::start_perf();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        for tab in onglet::ORDRE.into_iter().chain([ACCUEIL]) {
            config::update(|c| (c.bureaux_apercus, c.bureaux_ecran, c.au_dessus) = (true, "*".into(), true));
            let mut u = essai(tab);
            if tab == onglet::GENERAL {
                (u.retour, u.avis) = (Some("22/12/2026 à 12:10".into()), Some(tr("C'est fait : la sauvegarde est restaurée.", "Done: the backup is restored.").into()));
            }
            let pal = palette();
            let [r, g, b] = pal.solid;
            u.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
            u.draw_content(&pal);
            // Tout l'onglet d'un coup, même ce qu'il faut faire défiler.
            u.canvas = Canvas::new(W as i32, (u.content_h.ceil() as i32).max(H as i32));
            u.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
            u.hits.clear();
            u.draw_sidebar(&pal);
            u.draw_content(&pal);
            crate::render::enregistrer(&u.canvas, &format!("reglages{tab}"));
        }
    }

    /// Les vraies boîtes de Windows, ouvertes sur un bureau invisible : enregistrer une
    /// sauvegarde, puis demander à la restaurer et répondre « Non ». (Dossier d'essai.)
    /// `cargo test --release sauvegarde_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sauvegarde_reelle() {
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = Config::default());
        let cible = stash::app_dir().join("essai sauvegarde.json");
        let _ = std::fs::remove_file(&cible);
        let bureau = unsafe { CreateDesktopW(w!("FerrisdeskEssai"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null()) };
        assert!(bureau != 0);
        let chemin = cible.display().to_string();
        let fenetres = std::thread::spawn(move || unsafe {
            assert!(SetThreadDesktop(bureau) != 0);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            UI.with(|u| *u.borrow_mut() = Some(essai(onglet::GENERAL)));
            sauvegarde_demandee(HWND::default(), SAUVER);
            let avis = with_ui(|u| u.avis.clone()).flatten();
            sauvegarde_demandee(HWND::default(), RESTAURER);
            (avis, GetCurrentThreadId())
        });
        let main = std::thread::spawn(move || unsafe {
            assert!(SetThreadDesktop(bureau) != 0);
            let texte = |h: HWND| {
                let mut b = [0u16; 1024];
                let n = SendMessageW(h, WM_GETTEXT, WPARAM(b.len()), LPARAM(b.as_mut_ptr() as isize)).0 as usize;
                String::from_utf16_lossy(&b[..n])
            };
            unsafe extern "system" fn chaque(h: HWND, lp: LPARAM) -> BOOL {
                (*(lp.0 as *mut Vec<HWND>)).push(h);
                TRUE
            }
            let enfants = |h: HWND, classe: &str| {
                let mut v: Vec<HWND> = Vec::new();
                let _ = EnumChildWindows(h, Some(chaque), LPARAM(&mut v as *mut _ as isize));
                v.retain(|h| {
                    let mut b = [0u16; 64];
                    let n = GetClassNameW(*h, &mut b) as usize;
                    String::from_utf16_lossy(&b[..n]) == classe
                });
                v
            };
            // La prochaine boîte, une fois prête.
            let boite = |classe: &str| {
                for _ in 0..200 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    let h = FindWindowW(w!("#32770"), PCWSTR::null()).unwrap_or_default();
                    let mut pid = 0;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if pid == GetCurrentProcessId() && IsWindowVisible(h).as_bool() && !enfants(h, classe).is_empty() {
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        return h;
                    }
                }
                panic!("aucune boîte");
            };
            let mut vu = Vec::new();
            for _ in 0..2 {
                let h = boite("Edit");
                let champ = enfants(h, "Edit")[0];
                vu.push(format!("{} | {}", texte(h), texte(champ)));
                let t = wide(&chemin);
                SendMessageW(champ, WM_SETTEXT, WPARAM(0), LPARAM(t.as_ptr() as isize));
                let _ = PostMessageW(h, WM_COMMAND, WPARAM(1), LPARAM(0));
                while IsWindow(h).as_bool() {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            let h = boite("Static");
            vu.push(enfants(h, "Static").into_iter().map(texte).collect::<String>());
            let _ = PostMessageW(h, WM_COMMAND, WPARAM(7), LPARAM(0));
            vu
        });
        let vu = main.join().unwrap();
        let (avis, _) = fenetres.join().unwrap();
        println!("{}\n{avis:?}", vu.join("\n---\n"));
        assert!(vu[0].contains(&sauvegarde::nom_propose()[..20]) && vu[2].contains("0 enclos") | vu[2].contains("0 pens"));
        assert!(avis.unwrap().contains("essai sauvegarde.json") && Sauvegarde::lire(&cible).is_ok());
        // Répondu « Non » : rien n'attend le prochain démarrage.
        assert!(sauvegarde::avant().is_none() && !stash::app_dir().join("restauration.json").exists());
    }

    /// Choisir un raccourci au clavier (l'état des touches n'est changé que pour ce test) :
    /// `FERRISDESK_RENDU=dossier cargo test --release choix_raccourci -- --ignored`
    #[test]
    #[ignore]
    fn choix_raccourci() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{SetKeyboardState, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT};
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = Config::default());
        let mut u = essai(onglet::RACCOURCIS);
        let dessiner = |u: &mut Ui, nom: &str| {
            let pal = palette();
            let [r, g, b] = pal.solid;
            u.canvas = Canvas::new(W as i32, 900);
            u.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
            u.hits.clear();
            u.draw_sidebar(&pal);
            u.draw_content(&pal);
            crate::render::enregistrer(&u.canvas, nom);
        };
        let tenir = |l: &[u16]| {
            let mut e = [0u8; 256];
            l.iter().for_each(|v| e[*v as usize] = 0x80);
            unsafe { SetKeyboardState(&e).unwrap() };
        };
        let cliquer = |u: &mut Ui, a: Action| {
            let i = u.hits.iter().position(|h| matches!(h.act, Act::Raccourci(b) if a == b)).unwrap();
            u.activate(i, 0.0);
        };
        let (win, ctrl, alt, maj) = (VK_LWIN.0, VK_CONTROL.0, VK_MENU.0, VK_SHIFT.0);
        dessiner(&mut u, "raccourcis0");
        // Une combinaison qui gênerait est refusée, puis une bonne est prise.
        cliquer(&mut u, Action::Dock);
        tenir(&[ctrl]);
        u.touche(ctrl as u32, true);
        assert_eq!(u.capture.as_ref().unwrap().1.debut, "Ctrl + ");
        u.touche('C' as u32, true);
        assert!(u.capture.as_ref().unwrap().1.refus.is_some());
        dessiner(&mut u, "raccourcis1");
        tenir(&[win, alt]);
        u.touche(alt as u32, true);
        u.touche('J' as u32, true);
        assert!(u.capture.is_none());
        assert_eq!(Action::Dock.touches(&config::get()).map(raccourcis::texte).as_deref(), Some("Win + Alt + J"));
        // Suppr l'enlève ; Échap ne change rien.
        cliquer(&mut u, Action::Notifs);
        tenir(&[]);
        u.touche(0x2E, true);
        assert_eq!(Action::Notifs.touches(&config::get()), None);
        cliquer(&mut u, Action::Rabat);
        u.touche(0x1B, true);
        assert!(u.capture.is_none() && Action::Rabat.touches(&config::get()).is_some());
        // Ctrl + Alt : permis, avec un avertissement.
        cliquer(&mut u, Action::Rabat);
        tenir(&[ctrl, alt, maj]);
        u.touche('K' as u32, true);
        dessiner(&mut u, "raccourcis2");
        let i = u.hits.iter().position(|h| matches!(h.act, Act::RaccourcisOrigine)).unwrap();
        u.activate(i, 0.0);
        assert!(config::get().raccourcis.is_empty());
        tenir(&[]);
        config::update(|c| c.raccourcis_actifs = false);
        raccourcis::appliquer();
    }

    /// Taper une ville, valider, puis en choisir une autre (en ligne, dossier d'essai) :
    /// `FERRISDESK_RENDU=dossier cargo test --release saisie_ville -- --ignored`
    #[test]
    #[ignore]
    fn saisie_ville() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| (c.ilot_meteo, c.meteo_ville) = (true, String::new()));
        let mut u = essai(onglet::ILOT);
        u.viser_ville = true;
        let dessiner = |u: &mut Ui, nom: &str| {
            let pal = palette();
            let [r, g, b] = pal.solid;
            u.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
            u.hits.clear();
            u.draw_sidebar(&pal);
            u.draw_content(&pal);
            crate::render::enregistrer(&u.canvas, nom);
        };
        dessiner(&mut u, "ville0"); // amène le champ à l'écran et l'active
        for c in "St-Jéromex".chars() {
            u.taper(c as u32, None);
        }
        u.taper(8, None);
        assert_eq!(u.saisie.as_deref(), Some("St-Jérome"));
        dessiner(&mut u, "ville1");
        u.taper(13, None);
        let attendre = |f: &dyn Fn() -> bool| assert!((0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            f()
        }), "{:?} {:?}", crate::sysinfo::meteo_status().lock(), config::get().meteo_ville);
        attendre(&|| crate::sysinfo::meteo().is_some());
        assert!(config::get().meteo_ville.starts_with("Saint-Jérôme, Québec"));
        dessiner(&mut u, "ville2");
        let i = u.hits.iter().position(|h| matches!(&h.act, Act::VilleChoix(v) if v.nom.contains("France"))).unwrap();
        u.activate(i, 0.0);
        attendre(&|| crate::sysinfo::meteo().is_some_and(|m| m.place.contains("France")));
        println!("{:?}", crate::sysinfo::meteo().unwrap().place);
    }
}
