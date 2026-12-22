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

use crate::config::{self, Coin, Config, CouleurReserve, DosRabat, Effet, IlotCouleur, IlotPosition, IlotStyle, Langue, TailleIcones, Theme};
use crate::enclos;
use crate::i18n::tr;
use crate::render::{Canvas, Text};
use crate::{stash, Surface};

const WM_REDESSINER: u32 = WM_APP + 40;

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

fn is_dark() -> bool {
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
    PageCapteurs,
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
    open_tab(3);
}

/// Ouvre les réglages directement sur un onglet.
pub fn open_tab(tab: usize) {
    open();
    if let Some(h) = with_ui(|u| {
        u.tab = tab;
        u.hwnd
    }) {
        unsafe {
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// Premier lancement : la même fenêtre, avec les choix essentiels. Ils s'appliquent tout de
/// suite, comme dans les réglages : on voit ce qu'on choisit.
pub fn ouvrir_accueil() {
    open_tab(ACCUEIL);
    if let Some(h) = with_ui(|u| u.hwnd) {
        let t = wide(&format!("Ferrisdesk — {}", tr("Bienvenue", "Welcome")));
        unsafe {
            let _ = SetWindowTextW(h, PCWSTR(t.as_ptr()));
        }
    }
}

/// Ouvre la fenêtre de réglages (ou la ramène devant si elle est déjà ouverte).
pub fn open() {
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
        };
        UI.with(|u| *u.borrow_mut() = Some(ui));
        fit_to_dpi(hwnd, GetDpiForWindow(hwnd), None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn title() -> String {
    format!("Ferrisdesk — {}", tr("Réglages", "Settings"))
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
        self.label(24.0 * s, 52.0 * s, tr("Ton bureau, en Rust", "Your desktop, in Rust"), 12.0, p.sub);

        let tabs = [tr("Général", "General"), tr("Rabat", "Flap"), tr("Enclos", "Pens"), tr("Îlot", "Island"), "Widgets", "Dock", tr("Apparence", "Appearance"), tr("À propos", "About"), "Performances"];
        // L'onglet 8 (Performances), ajouté après les autres, s'affiche juste après le Dock.
        for (rang, i) in [0, 1, 2, 3, 4, 5, 8, 6, 7].into_iter().enumerate() {
            let name = tabs[i];
            let r = (12.0 * s, (92.0 + rang as f32 * 44.0) * s, (SIDE - 24.0) * s, 38.0 * s);
            let sel = self.tab == i;
            if sel || self.hot(r) {
                let (c, a) = if sel { p.card_hot } else { p.card };
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 6.0 * s, c, a + 0.04);
            }
            if sel {
                self.canvas.fill_round_rect(r.0, r.1 + 10.0 * s, 3.0 * s, r.3 - 20.0 * s, 1.5 * s, p.accent, 1.0);
            }
            self.label(r.0 + 16.0 * s, r.1 + 10.0 * s, name, 14.0, p.text);
            self.hits.push(Hit { r, act: Act::Tab(i) });
        }
    }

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

        match self.tab {
            ACCUEIL => self.accueil(p, x, &mut y, w, &c),
            0 => {
                self.title(p, x, &mut y, tr("Général", "General"));
                let lang = match c.langue {
                    Langue::Auto => 0,
                    Langue::Fr => 1,
                    Langue::En => 2,
                };
                self.segmented(p, x, &mut y, w, tr("Langue", "Language"), &[tr("Automatique", "Automatic"), "Français", "English"], lang, |i| {
                    Box::new(move |c: &mut Config| c.langue = [Langue::Auto, Langue::Fr, Langue::En][i])
                });
                let auto = stash::autostart_enabled();
                self.toggle(p, x, &mut y, w, tr("Démarrer avec Windows", "Start with Windows"), tr("Ferrisdesk se lance à l'ouverture de session.", "Ferrisdesk starts when you sign in."), auto, Act::Autostart(!auto));
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Menu clic droit du bureau", "Desktop right-click menu"),
                    tr("Ajoute « Réglages de Ferrisdesk » (Windows 11 : dans « Afficher plus d'options »).", "Adds “Ferrisdesk settings” (Windows 11: under “Show more options”)."),
                    c.menu_bureau,
                    Act::Set(Box::new(|c| c.menu_bureau = !c.menu_bureau)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Impr écran ouvre la capture", "Print Screen opens screen capture"),
                    tr("Choisis une zone de l'écran, comme avec Win + Maj + S.", "Pick an area of the screen, as with Win + Shift + S."),
                    c.impr_ecran,
                    Act::Set(Box::new(|c| c.impr_ecran = !c.impr_ecran)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Toujours au-dessus des fenêtres", "Always on top of windows"),
                    tr("Sinon, le rabat reste collé au bureau, sous les fenêtres.", "Otherwise the flap stays on the desktop, under windows."),
                    c.au_dessus,
                    Act::Set(Box::new(|c| c.au_dessus = !c.au_dessus)),
                );
            }
            1 => {
                self.title(p, x, &mut y, tr("Rabat", "Flap"));
                self.toggle_rabat(p, x, &mut y, w, &c);
                let coin = match c.coin {
                    Coin::HautGauche => 0,
                    Coin::HautDroite => 1,
                    Coin::BasGauche => 2,
                    Coin::BasDroite => 3,
                };
                self.segmented(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Coin de l'écran", "Screen corner"),
                    &[tr("Haut gauche", "Top left"), tr("Haut droite", "Top right"), tr("Bas gauche", "Bottom left"), tr("Bas droite", "Bottom right")],
                    coin,
                    |i| Box::new(move |c: &mut Config| c.coin = [Coin::HautGauche, Coin::HautDroite, Coin::BasGauche, Coin::BasDroite][i]),
                );
                self.slider(p, x, &mut y, w, tr("Taille du rabat ouvert", "Open flap size"), c.taille_ouvert, config::OUVERT_MIN, config::OUVERT_MAX, "px", |c, v| c.taille_ouvert = v);
                self.slider(p, x, &mut y, w, tr("Taille du coin replié", "Folded corner size"), c.taille_ferme, config::FERME_MIN, config::FERME_MAX, "px", |c, v| c.taille_ferme = v);
                self.button(p, x, &mut y, tr("Ouvrir le dossier de la réserve", "Open the stash folder"), Act::OpenStash);
            }
            2 => {
                self.title(p, x, &mut y, tr("Enclos", "Pens"));
                self.button_row(
                    p,
                    x,
                    &mut y,
                    &[
                        (tr("+ Nouvel enclos", "+ New pen"), Act::Enclos(enclos::CMD_NEW)),
                        (tr("+ Enclos d'un dossier…", "+ Folder pen…"), Act::Enclos(enclos::CMD_NEW_FOLDER)),
                        (tr("Ranger le bureau", "Tidy the desktop"), Act::Enclos(enclos::CMD_TIDY)),
                    ],
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Verrouiller tous les enclos", "Lock all pens"),
                    tr("Plus de déplacement ni de redimensionnement par accident.", "No more accidental moving or resizing."),
                    c.enclos_verrou,
                    Act::Set(Box::new(|c| c.enclos_verrou = !c.enclos_verrou)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Masquer la barre de titre", "Hide the title bar"),
                    tr("Pour tous, sauf ceux réglés à part (clic droit sur un enclos → Barre de titre).", "For all pens, except those set on their own (right-click a pen → Title bar)."),
                    c.enclos_titre_masque,
                    Act::Set(Box::new(|c| c.enclos_titre_masque = !c.enclos_titre_masque)),
                );
                if c.enclos_titre_masque {
                    self.toggle(
                        p,
                        x,
                        &mut y,
                        w,
                        tr("La montrer au passage de la souris", "Show it when the mouse passes over"),
                        tr(
                            "Sinon elle reste cachée : déplace l'enclos par son bord haut, le clic droit donne le reste.",
                            "Otherwise it stays hidden: drag the pen by its top edge, right-click for the rest.",
                        ),
                        c.enclos_titre_survol,
                        Act::Set(Box::new(|c| c.enclos_titre_survol = !c.enclos_titre_survol)),
                    );
                }
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Dessiner un rectangle pour créer un enclos", "Draw a rectangle to create a pen"),
                    tr("Clic gauche maintenu sur le bureau vide, puis relâche.", "Hold left-click on the empty desktop, then release."),
                    c.enclos_dessiner,
                    Act::Set(Box::new(|c| c.enclos_dessiner = !c.enclos_dessiner)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Double-clic sur le bureau pour tout cacher", "Double-click the desktop to hide everything"),
                    tr("Un double-clic sur le bureau vide cache ou montre les enclos.", "Double-clicking empty desktop hides or shows the pens."),
                    c.enclos_double_clic,
                    Act::Set(Box::new(|c| c.enclos_double_clic = !c.enclos_double_clic)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Cacher aussi les icônes du bureau", "Also hide desktop icons"),
                    tr("Pour un bureau parfaitement vide d'un double-clic.", "For a perfectly clean desktop in one double-click."),
                    c.enclos_cacher_icones,
                    Act::Set(Box::new(|c| c.enclos_cacher_icones = !c.enclos_cacher_icones)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Ranger automatiquement les nouveaux fichiers", "Automatically sort new files"),
                    tr("Selon la règle de tri de chaque enclos (clic droit sur l'enclos).", "Using each pen's sorting rule (right-click a pen)."),
                    c.enclos_tri_auto,
                    Act::Set(Box::new(|c| c.enclos_tri_auto = !c.enclos_tri_auto)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Déplier les enclos repliés au survol", "Unroll rolled-up pens on hover"),
                    tr("Double-clic sur le titre d'un enclos pour le replier.", "Double-click a pen title to roll it up."),
                    c.enclos_survol,
                    Act::Set(Box::new(|c| c.enclos_survol = !c.enclos_survol)),
                );
                let ic = match c.enclos_icones {
                    TailleIcones::Petite => 0,
                    TailleIcones::Moyenne => 1,
                    TailleIcones::Grande => 2,
                };
                self.segmented(p, x, &mut y, w, tr("Taille des icônes", "Icon size"), &[tr("Petite", "Small"), tr("Moyenne", "Medium"), tr("Grande", "Large")], ic, |i| {
                    Box::new(move |c: &mut Config| c.enclos_icones = [TailleIcones::Petite, TailleIcones::Moyenne, TailleIcones::Grande][i])
                });
                let ef = match c.enclos_effet {
                    Effet::VerreDepoli => 0,
                    Effet::Flou => 1,
                    Effet::Teinte => 2,
                    Effet::VerreTransparent => 3,
                };
                self.segmented(p, x, &mut y, w, tr("Effet", "Effect"), &[tr("Verre dépoli", "Frosted"), "Mica", tr("Opaque", "Solid"), tr("Verre clair", "Clear glass")], ef, |i| {
                    Box::new(move |c: &mut Config| c.enclos_effet = [Effet::VerreDepoli, Effet::Flou, Effet::Teinte, Effet::VerreTransparent][i])
                });
                self.slider(p, x, &mut y, w, tr("Opacité de la teinte", "Tint opacity"), c.enclos_opacite, 0, 90, "%", |c, v| c.enclos_opacite = v);
            }
            3 => {
                self.title(p, x, &mut y, tr("Îlot", "Island"));
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Afficher l'îlot", "Show the island"),
                    tr("En haut de l'écran : heure, musique, batterie. Clic pour l'ouvrir.", "At the top of the screen: time, music, battery. Click to open it."),
                    c.ilot,
                    Act::Set(Box::new(|c| c.ilot = !c.ilot)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Un îlot sur chaque écran", "An island on every screen"),
                    tr("Sinon, seulement sur l'écran principal.", "Otherwise, only on the main screen."),
                    c.ilot_tous_ecrans,
                    Act::Set(Box::new(|c| c.ilot_tous_ecrans = !c.ilot_tous_ecrans)),
                );
                let st = match c.ilot_style {
                    IlotStyle::Pilule => 0,
                    IlotStyle::Encoche => 1,
                    IlotStyle::Barre => 2,
                };
                self.segmented(p, x, &mut y, w, tr("Forme", "Shape"), &[tr("Pilule", "Pill"), tr("Encoche", "Notch"), tr("Barre", "Bar")], st, |i| {
                    Box::new(move |c: &mut Config| c.ilot_style = [IlotStyle::Pilule, IlotStyle::Encoche, IlotStyle::Barre][i])
                });
                self.couleurs(p, x, &mut y, w, c.ilot_couleur, |c, v| c.ilot_couleur = v);
                let pos = match c.ilot_position {
                    IlotPosition::Gauche => 0,
                    IlotPosition::Centre => 1,
                    IlotPosition::Droite => 2,
                };
                self.segmented(p, x, &mut y, w, tr("Position", "Position"), &[tr("Gauche", "Left"), tr("Centre", "Center"), tr("Droite", "Right")], pos, |i| {
                    Box::new(move |c: &mut Config| c.ilot_position = [IlotPosition::Gauche, IlotPosition::Centre, IlotPosition::Droite][i])
                });
                self.slider(p, x, &mut y, w, tr("Taille", "Size"), c.ilot_taille, 70, 160, "%", |c, v| c.ilot_taille = v);
                self.slider(p, x, &mut y, w, tr("Opacité du fond", "Background opacity"), c.ilot_opacite, 30, 100, "%", |c, v| c.ilot_opacite = v);
                let toggles: [(&str, &str, bool, fn(&mut Config)); 9] = [
                    (tr("Morceau en cours", "Now playing"), tr("Titre et pochette dans l'îlot replié. L'onglet Lecture, lui, est toujours là.", "Title and cover in the closed island. The player tab is always there."), c.ilot_media, |c| c.ilot_media = !c.ilot_media),
                    ("Notifications", tr("Une cloche à gauche de l'heure, et leur liste dans l'îlot.", "A bell left of the clock, and their list in the island."), c.ilot_notifs, |c| c.ilot_notifs = !c.ilot_notifs),
                    (tr("Annoncer les nouvelles notifications", "Announce new notifications"), tr("Elles s'affichent 6 secondes dans l'îlot replié.", "They show for 6 seconds in the closed island."), c.ilot_notif_annonce, |c| c.ilot_notif_annonce = !c.ilot_notif_annonce),
                    (tr("Date", "Date"), tr("À côté de l'heure.", "Next to the time."), c.ilot_date, |c| c.ilot_date = !c.ilot_date),
                    (tr("Secondes", "Seconds"), tr("L'heure avec les secondes.", "The time with seconds."), c.ilot_secondes, |c| c.ilot_secondes = !c.ilot_secondes),
                    (tr("Batterie", "Battery"), tr("Sur les portables seulement.", "Laptops only."), c.ilot_batterie, |c| c.ilot_batterie = !c.ilot_batterie),
                    (
                        tr("Molette = volume", "Wheel = volume"),
                        tr("Molette sur l'îlot pour le volume, clic molette pour couper le son.", "Scroll on the island for volume, middle-click to mute."),
                        c.ilot_molette,
                        |c| c.ilot_molette = !c.ilot_molette,
                    ),
                    (
                        tr("Réduire en fine ligne", "Shrink to a thin line"),
                        tr("L'îlot devient une ligne et revient quand la souris approche.", "The island becomes a line and returns when the mouse comes near."),
                        c.ilot_ligne,
                        |c| c.ilot_ligne = !c.ilot_ligne,
                    ),
                    (
                        tr("Se cacher en plein écran", "Hide in full screen"),
                        tr("Pendant les jeux, vidéos et présentations.", "During games, videos and presentations."),
                        c.ilot_plein_ecran,
                        |c| c.ilot_plein_ecran = !c.ilot_plein_ecran,
                    ),
                ];
                for (label, desc, on, f) in toggles {
                    self.toggle(p, x, &mut y, w, label, desc, on, Act::Set(Box::new(f)));
                }
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Masquer automatiquement", "Hide automatically"),
                    tr("L'îlot se range en haut et revient quand la souris touche le bord de l'écran.", "The island slides away and returns when the mouse touches the screen edge."),
                    c.ilot_auto,
                    Act::Set(Box::new(|c| c.ilot_auto = !c.ilot_auto)),
                );
                if c.ilot_auto {
                    self.toggle(
                        p,
                        x,
                        &mut y,
                        w,
                        tr("Seulement si une fenêtre est maximisée", "Only when a window is maximized"),
                        tr("Sur chaque écran séparément. Sinon, l'îlot se masque tout le temps.", "On each screen separately. Otherwise, the island is always hidden."),
                        c.ilot_auto_max,
                        Act::Set(Box::new(|c| c.ilot_auto_max = !c.ilot_auto_max)),
                    );
                }
                self.label(x, y + 6.0 * self.scale, tr("À la place de Windows", "Instead of Windows"), 16.0, p.text);
                y += 36.0 * self.scale;
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Volume dans l'îlot", "Volume in the island"),
                    tr("Remplace la barre de son de Windows, en bas de l'écran.", "Replaces the Windows volume bar at the bottom of the screen."),
                    c.remplace_volume,
                    Act::Set(Box::new(|c| c.remplace_volume = !c.remplace_volume)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Bulles de notification dans l'îlot", "Notification pop-ups in the island"),
                    tr("Les boutons des bulles (répondre, reporter…) ne sont pas repris.", "The buttons of the pop-ups (reply, snooze…) are not carried over."),
                    c.remplace_bulles,
                    // L'îlot doit pouvoir les montrer.
                    Act::Set(Box::new(|c| {
                        c.remplace_bulles = !c.remplace_bulles;
                        if c.remplace_bulles {
                            (c.ilot_notifs, c.ilot_notif_annonce) = (true, true);
                        }
                    })),
                );
                // Extras du panneau
                self.label(x, y + 6.0 * self.scale, tr("Panneau de l'îlot", "Island panel"), 16.0, p.text);
                y += 36.0 * self.scale;
                let extras: [(&str, &str, bool, fn(&mut Config)); 4] = [
                    (
                        tr("Étagère de fichiers", "File shelf"),
                        tr("Dépose des fichiers sur l'îlot pour les garder sous la main.", "Drop files on the island to keep them at hand."),
                        c.ilot_etagere,
                        |c| c.ilot_etagere = !c.ilot_etagere,
                    ),
                    (
                        tr("Historique du presse-papiers", "Clipboard history"),
                        tr("Les 12 derniers textes copiés, en mémoire seulement.", "The last 12 copied texts, kept in memory only."),
                        c.ilot_presse,
                        |c| c.ilot_presse = !c.ilot_presse,
                    ),
                    (tr("Bulle « Copié »", "\"Copied\" bubble"), tr("Un petit signe dans l'îlot à chaque copie.", "A small sign in the island on every copy."), c.ilot_bulle_copie, |c| {
                        c.ilot_bulle_copie = !c.ilot_bulle_copie
                    }),
                    (tr("Son du minuteur", "Timer sound"), tr("À la fin du minuteur et de chaque phase du Pomodoro.", "When a timer or Pomodoro phase ends."), c.ilot_son, |c| {
                        c.ilot_son = !c.ilot_son
                    }),
                ];
                for (label, desc, on, f) in extras {
                    self.toggle(p, x, &mut y, w, label, desc, on, Act::Set(Box::new(f)));
                }
                self.slider(p, x, &mut y, w, tr("Pomodoro : concentration", "Pomodoro: focus"), c.pomodoro_travail, 5, 90, "min", |c, v| c.pomodoro_travail = v);
                self.slider(p, x, &mut y, w, tr("Pomodoro : pause", "Pomodoro: break"), c.pomodoro_pause, 1, 30, "min", |c, v| c.pomodoro_pause = v);
                // Météo et performances
                self.label(x, y + 6.0 * self.scale, tr("Météo et performances", "Weather and performance"), 16.0, p.text);
                y += 36.0 * self.scale;
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Performances dans la pilule", "Performance in the pill"),
                    tr("Mesures à choisir dans l'onglet Performances. Un clic dessus ouvre le Gestionnaire des tâches.", "Choose the readings in the Performance tab. Clicking them opens Task Manager."),
                    c.ilot_perf,
                    Act::Set(Box::new(|c| c.ilot_perf = !c.ilot_perf)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Mises à jour dans la pilule", "Updates in the pill"),
                    tr("Une icône avec leur nombre. Ferrisdesk cherche alors toutes les 3 heures.", "An icon with their number. Ferrisdesk then checks every 3 hours."),
                    c.ilot_maj,
                    Act::Set(Box::new(|c| c.ilot_maj = !c.ilot_maj)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Météo", "Weather"),
                    tr("Va en ligne : la position de ta ville est envoyée à open-meteo.com.", "Goes online: your city's location is sent to open-meteo.com."),
                    c.ilot_meteo,
                    Act::Set(Box::new(|c| c.ilot_meteo = !c.ilot_meteo)),
                );
                if c.ilot_meteo {
                    let ville = c.meteo_ville.clone();
                    self.champ_ville(p, x, &mut y, w, &ville);
                }
                // Mode discret
                self.label(x, y + 6.0 * self.scale, tr("Mode discret", "Quiet mode"), 16.0, p.text);
                y += 34.0 * self.scale;
                self.label(
                    x,
                    y,
                    tr("L'îlot se cache quand ces applis sont au premier plan.", "The island hides while these apps are in front."),
                    12.0,
                    p.sub,
                );
                y += 20.0 * self.scale;
                self.label(
                    x,
                    y,
                    tr("Pour en ajouter : clic droit sur l'îlot pendant que l'appli est devant.", "To add one: right-click the island while the app is in front."),
                    12.0,
                    p.sub,
                );
                y += 28.0 * self.scale;
                let list = c.ilot_discret.clone();
                if list.is_empty() {
                    self.label(x, y, tr("Aucune appli pour l'instant.", "No app yet."), 12.5, p.text);
                    y += 26.0 * self.scale;
                }
                for app in list {
                    let a = app.clone();
                    let label = format!("{app}   ×");
                    self.button(p, x, &mut y, &label, Act::Set(Box::new(move |c| c.ilot_discret.retain(|x| *x != a))));
                }
            }
            4 => {
                self.title(p, x, &mut y, "Widgets");
                self.button_row(
                    p,
                    x,
                    &mut y,
                    &[
                        (tr("+ Horloge", "+ Clock"), Act::Widget(0)),
                        (tr("+ Calendrier", "+ Calendar"), Act::Widget(1)),
                        (tr("+ Mémo", "+ Memo"), Act::Widget(2)),
                        (tr("+ Performances", "+ Performance"), Act::Widget(3)),
                    ],
                );
                self.label(
                    x,
                    y,
                    tr("Tire un widget pour le déplacer, ses bords pour le redimensionner. Clic droit : options.", "Drag a widget to move it, its edges to resize it. Right-click: options."),
                    12.0,
                    p.sub,
                );
                y += 30.0 * self.scale;
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Secondes sur l'horloge", "Seconds on the clock"),
                    tr("Double-clic sur l'horloge : numérique ou analogique.", "Double-click the clock: digital or analog."),
                    c.widget_secondes,
                    Act::Set(Box::new(|c| c.widget_secondes = !c.widget_secondes)),
                );
                // Agenda
                self.label(x, y + 6.0 * self.scale, tr("Agenda du calendrier", "Calendar source"), 16.0, p.text);
                y += 34.0 * self.scale;
                let src = if c.agenda_source.is_empty() { tr("Aucun agenda.", "No calendar.").to_string() } else { c.agenda_source.clone() };
                let shown: String = if src.chars().count() > 70 { format!("{}…", src.chars().take(70).collect::<String>()) } else { src };
                self.label(x, y, &shown, 12.5, p.text);
                y += 22.0 * self.scale;
                let st = crate::agenda::status().lock().map(|s| s.clone()).unwrap_or_default();
                if !st.is_empty() {
                    self.label(x, y, &st, 12.0, p.sub);
                    y += 22.0 * self.scale;
                }
                self.label(
                    x,
                    y,
                    tr(
                        "Pour l'ajouter : copie le lien .ics (Google Agenda : « adresse secrète au format iCal »), puis clic droit sur le calendrier.",
                        "To add one: copy the .ics link (Google Calendar: \"secret address in iCal format\"), then right-click the calendar.",
                    ),
                    12.0,
                    p.sub,
                );
                y += 22.0 * self.scale;
                self.label(x, y, tr("Le lien n'est envoyé nulle part : Ferrisdesk le lit lui-même toutes les 30 minutes.", "The link is sent nowhere: Ferrisdesk reads it itself every 30 minutes."), 12.0, p.sub);
            }
            5 => {
                self.title(p, x, &mut y, "Dock");
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Afficher le dock", "Show the dock"),
                    tr("En bas de l'écran : tes applis, et celles qui sont ouvertes.", "At the bottom of the screen: your apps, and the open ones."),
                    c.dock,
                    Act::Set(Box::new(|c| c.dock = !c.dock)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Remplacer la barre des tâches de Windows", "Replace the Windows taskbar"),
                    tr(
                        "La barre de Windows est cachée tant que Ferrisdesk tourne. Décoche pour la remettre telle quelle.",
                        "The Windows taskbar is hidden while Ferrisdesk runs. Uncheck to bring it back as it was.",
                    ),
                    c.dock_barre,
                    Act::Set(Box::new(|c| c.dock_barre = !c.dock_barre)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Un dock sur chaque écran", "A dock on every screen"),
                    tr("Sinon, seulement sur l'écran principal.", "Otherwise, only on the main screen."),
                    c.dock_tous_ecrans,
                    Act::Set(Box::new(|c| c.dock_tous_ecrans = !c.dock_tous_ecrans)),
                );
                self.couleurs(p, x, &mut y, w, c.dock_couleur, |c, v| c.dock_couleur = v);
                self.slider(p, x, &mut y, w, tr("Opacité du fond", "Background opacity"), c.dock_opacite, 30, 100, "%", |c, v| c.dock_opacite = v);
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Seulement les fenêtres de l'écran", "Only this screen's windows"),
                    tr("Chaque dock montre ce qui est ouvert sur son écran.", "Each dock shows what is open on its own screen."),
                    c.dock_fenetres_ecran,
                    Act::Set(Box::new(|c| c.dock_fenetres_ecran = !c.dock_fenetres_ecran)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Épingles propres à chaque écran", "Separate pins per screen"),
                    tr("Garde ou retire une appli sur un écran sans toucher aux autres.", "Keep or remove an app on one screen without touching the others."),
                    c.dock_par_ecran,
                    Act::Set(Box::new(|c| c.dock_par_ecran = !c.dock_par_ecran)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Aperçus au survol", "Previews on hover"),
                    tr("Les fenêtres de l'appli en miniature au-dessus de son icône.", "The app's windows as thumbnails above its icon."),
                    c.dock_apercus,
                    Act::Set(Box::new(|c| c.dock_apercus = !c.dock_apercus)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Pastilles", "Badges"),
                    tr("Corbeille, messages non lus, fenêtres qui réclament l'attention.", "Recycle Bin, unread messages, windows asking for attention."),
                    c.dock_pastilles,
                    Act::Set(Box::new(|c| c.dock_pastilles = !c.dock_pastilles)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Heure dans le dock", "Clock in the dock"),
                    tr(
                        "Quand le dock remplace la barre des tâches. Sinon, elle reste dans l'îlot.",
                        "When the dock replaces the taskbar. Otherwise it stays in the island.",
                    ),
                    c.dock_heure,
                    Act::Set(Box::new(|c| c.dock_heure = !c.dock_heure)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Zone de notification dans le dock", "Notification area in the dock"),
                    tr(
                        "Icônes des applis, réseau, volume. Sinon, dans un onglet de l'îlot (si la barre est remplacée).",
                        "App icons, network, volume. Otherwise in an island tab (if the taskbar is replaced).",
                    ),
                    c.dock_zone,
                    Act::Set(Box::new(|c| c.dock_zone = !c.dock_zone)),
                );
                self.slider(p, x, &mut y, w, tr("Taille des icônes", "Icon size"), c.dock_taille, 28, 96, "px", |c, v| c.dock_taille = v);
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Effet loupe", "Magnification"),
                    tr("Les icônes grossissent sous la souris.", "Icons grow under the mouse."),
                    c.dock_loupe,
                    Act::Set(Box::new(|c| c.dock_loupe = !c.dock_loupe)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Fenêtres réduites à part", "Separate minimized windows"),
                    tr("Comme macOS : chaque fenêtre réduite a aussi sa vignette à droite.", "Like macOS: each minimized window also gets a tile on the right."),
                    c.dock_reduites,
                    Act::Set(Box::new(|c| c.dock_reduites = !c.dock_reduites)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Masquer automatiquement", "Hide automatically"),
                    tr("Le dock revient quand la souris touche le bas de l'écran.", "The dock comes back when the mouse touches the bottom of the screen."),
                    c.dock_auto,
                    Act::Set(Box::new(|c| c.dock_auto = !c.dock_auto)),
                );
                if c.dock_auto {
                    self.toggle(
                        p,
                        x,
                        &mut y,
                        w,
                        tr("Seulement si une fenêtre est maximisée", "Only when a window is maximized"),
                        tr("Sinon il reste visible. Chaque dock regarde son propre écran.", "Otherwise it stays visible. Each dock watches its own screen."),
                        c.dock_auto_max,
                        Act::Set(Box::new(|c| c.dock_auto_max = !c.dock_auto_max)),
                    );
                }
                self.label(
                    x,
                    y,
                    tr(
                        "Pour garder une appli : clic droit sur son icône → Garder dans le dock, ou dépose son .exe / raccourci sur le dock.",
                        "To keep an app: right-click its icon → Keep in dock, or drop its .exe / shortcut on the dock.",
                    ),
                    12.0,
                    p.sub,
                );
            }
            8 => {
                crate::sysinfo::start_perf();
                self.title(p, x, &mut y, "Performances");
                self.label(x, y, tr("Où les afficher", "Where to show them"), 16.0, p.text);
                y += 30.0 * self.scale;
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Dans le dock", "In the dock"),
                    tr("Icônes animées entre la Corbeille et les notifications.", "Animated icons between the Recycle Bin and the notifications."),
                    c.dock_perf,
                    Act::Set(Box::new(|c| c.dock_perf = !c.dock_perf)),
                );
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Dans l'îlot", "In the island"),
                    tr("À côté de l'heure. Moins il y a de mesures, plus l'îlot reste petit.", "Next to the clock. The fewer readings, the smaller the island."),
                    c.ilot_perf,
                    Act::Set(Box::new(|c| c.ilot_perf = !c.ilot_perf)),
                );
                self.button_row(p, x, &mut y, &[(tr("+ Widget Performances sur le bureau", "+ Performance widget on the desktop"), Act::Widget(3))]);
                y += 6.0 * self.scale;
                self.label(x, y, tr("Quoi afficher", "What to show"), 16.0, p.text);
                y += 30.0 * self.scale;
                let s = self.scale;
                let (gap, bh) = (6.0 * s, 38.0 * s);
                let bw = (w - gap * 3.0) / 4.0;
                for (i, m) in crate::perf::MESURES.into_iter().enumerate() {
                    let r = (x + (i % 4) as f32 * (bw + gap), y + (i / 4) as f32 * (bh + gap), bw, bh);
                    let on = c.perf_mesures.contains(&m);
                    if on {
                        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * s, p.accent, 0.95);
                    } else {
                        let hot = self.hot(r);
                        self.card(p, r, hot);
                    }
                    let tw = self.text.measure(m.nom(), 12.5 * s);
                    self.label(r.0 + (bw - tw) / 2.0, r.1 + 10.5 * s, m.nom(), 12.5, if on { [255, 255, 255] } else { p.text });
                    self.hits.push(Hit { r, act: Act::Set(Box::new(move |c| crate::perf::basculer(&mut c.perf_mesures, m))) });
                }
                y += 2.0 * (bh + gap) + 8.0 * s;
                let mesures = crate::sysinfo::perf();
                let absentes: Vec<&str> = crate::perf::MESURES.iter().filter(|m| mesures.pret && !m.existe(&mesures)).map(|m| m.nom()).collect();
                if !absentes.is_empty() {
                    self.label(x, y, &format!("{} {}", tr("Non disponible sur ce PC :", "Not available on this PC:"), absentes.join(", ")), 12.5, p.text);
                    y += 22.0 * s;
                }
                // D'où vient la température du processeur, ou comment l'obtenir.
                if let Some((_, source)) = crate::capteurs::cpu() {
                    self.label(x, y, &format!("{} {source}.", tr("Température du CPU lue par", "CPU temperature read by")), 12.0, p.sub);
                } else if mesures.cpu_temp.is_some() {
                    self.label(x, y, tr("La température du CPU vient du capteur de la carte mère : elle peut différer un peu de celle de la puce.", "The CPU temperature comes from the motherboard sensor: it may differ slightly from the chip's own."), 12.0, p.sub);
                } else if mesures.pret {
                    for l in [
                        tr("Température du CPU : ta carte mère ne la donne pas à Windows. Ferrisdesk peut la lire", "CPU temperature: your motherboard does not give it to Windows. Ferrisdesk can read it"),
                        tr("si LibreHardwareMonitor est ouvert, avec Options → Remote Web Server → Run coché.", "while LibreHardwareMonitor is open, with Options → Remote Web Server → Run ticked."),
                        tr("Core Temp, HWiNFO (mémoire partagée) et MSI Afterburner marchent aussi.", "Core Temp, HWiNFO (shared memory) and MSI Afterburner work too."),
                    ] {
                        self.label(x, y, l, 12.0, p.sub);
                        y += 18.0 * s;
                    }
                    y += 8.0 * s;
                    self.button(p, x, &mut y, tr("Télécharger LibreHardwareMonitor", "Download LibreHardwareMonitor"), Act::PageCapteurs);
                }
                y += 24.0 * s;
            }
            6 => {
                self.title(p, x, &mut y, tr("Apparence", "Appearance"));
                let th = match c.theme {
                    Theme::Systeme => 0,
                    Theme::Sombre => 1,
                    Theme::Clair => 2,
                };
                self.segmented(p, x, &mut y, w, tr("Thème des réglages", "Settings theme"), &[tr("Système", "System"), tr("Sombre", "Dark"), tr("Clair", "Light")], th, |i| {
                    Box::new(move |c: &mut Config| c.theme = [Theme::Systeme, Theme::Sombre, Theme::Clair][i])
                });
                let res = match c.couleur_reserve {
                    CouleurReserve::Sombre => 0,
                    CouleurReserve::Graphite => 1,
                    CouleurReserve::BleuNuit => 2,
                    CouleurReserve::Accent => 3,
                };
                self.segmented(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Couleur de la réserve", "Stash color"),
                    &[tr("Sombre", "Dark"), "Graphite", tr("Bleu nuit", "Midnight"), tr("Accent Windows", "Windows accent")],
                    res,
                    |i| Box::new(move |c: &mut Config| c.couleur_reserve = [CouleurReserve::Sombre, CouleurReserve::Graphite, CouleurReserve::BleuNuit, CouleurReserve::Accent][i]),
                );
                let dos = if c.dos_rabat == DosRabat::FondEcran { 0 } else { 1 };
                self.segmented(p, x, &mut y, w, tr("Dos du rabat", "Back of the flap"), &[tr("Fond d'écran en direct", "Live wallpaper"), tr("Papier", "Paper")], dos, |i| {
                    Box::new(move |c: &mut Config| c.dos_rabat = [DosRabat::FondEcran, DosRabat::Papier][i])
                });
            }
            _ => {
                self.title(p, x, &mut y, tr("À propos", "About"));
                let lines = [
                    format!("Ferrisdesk {}", env!("CARGO_PKG_VERSION")),
                    tr("Ton bureau Windows, en Rust : rabat, enclos, îlot, dock et widgets.", "Your Windows desktop, in Rust: flap, pens, island, dock and widgets.").to_string(),
                    tr("Compatible avec la plupart des fonds d'écran animés. Rien ne quitte ton PC, sauf ce que tu actives.", "Works with most animated wallpapers. Nothing leaves your PC except what you turn on.").to_string(),
                ];
                for (i, l) in lines.iter().enumerate() {
                    let (px, col) = if i == 0 { (16.0, p.text) } else { (13.0, p.sub) };
                    self.label(x, y, l, px, col);
                    y += 26.0 * s;
                }
                y += 12.0 * s;
                self.toggle(
                    p,
                    x,
                    &mut y,
                    w,
                    tr("Chercher les mises à jour", "Check for updates"),
                    tr("Au démarrage puis toutes les 6 h, sur GitHub. Rien n'est installé sans ton clic.", "At startup, then every 6 h, on GitHub. Nothing is installed without your click."),
                    c.maj_auto,
                    Act::Set(Box::new(|c| c.maj_auto = !c.maj_auto)),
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
                    self.label(x, y, &msg, 13.0, col);
                    y += 30.0 * s;
                }
                match &etat {
                    Etat::Disponible(r) => {
                        let t = if r.installable() { format!("{} {}", tr("Installer la version", "Install version"), r.version) } else { tr("Ouvrir la page de téléchargement", "Open the download page").to_string() };
                        self.button(p, x, &mut y, &t, Act::MajInstaller);
                        self.button(p, x, &mut y, tr("Voir les nouveautés", "See what's new"), Act::MajPage);
                    }
                    Etat::Verification | Etat::Telechargement | Etat::Installee(_) => {}
                    _ => self.button(p, x, &mut y, tr("Chercher maintenant", "Check now"), Act::MajVerifier),
                }
                self.button(p, x, &mut y, tr("Remettre les réglages par défaut", "Reset all settings"), Act::Reset);
            }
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

    fn toggle_rabat(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, c: &Config) {
        self.toggle(
            p,
            x,
            y,
            w,
            tr("Rabat", "Flap"),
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
                tr("Garde ce que tu copies, mots de passe compris. Jamais sur le disque.", "Keeps what you copy, passwords included. Never written to disk."),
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
        self.label(x, *y + 5.0 * s, tr("Les réglages : clic droit sur l'icône de Ferrisdesk,", "Settings: right-click the Ferrisdesk icon,"), 12.0, p.sub);
        self.label(x, *y + 21.0 * s, tr("près de l'horloge de Windows.", "near the Windows clock."), 12.0, p.sub);
        *y += 44.0 * s;
    }

    fn title(&mut self, p: &Pal, x: f32, y: &mut f32, t: &str) {
        self.label(x, *y, t, 26.0, p.text);
        *y += 58.0 * self.scale;
    }

    fn card(&mut self, p: &Pal, r: (f32, f32, f32, f32), hot: bool) {
        let (c, a) = if hot { p.card_hot } else { p.card };
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * self.scale, c, a);
    }

    /// Choix de la couleur du fond, pour l'îlot et pour le dock.
    fn couleurs(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, actuelle: IlotCouleur, poser: fn(&mut Config, IlotCouleur)) {
        const C: [IlotCouleur; 5] = [IlotCouleur::Noir, IlotCouleur::Graphite, IlotCouleur::Clair, IlotCouleur::Accent, IlotCouleur::Translucide];
        let noms = [tr("Noir", "Black"), "Graphite", tr("Clair", "Light"), tr("Accent", "Accent"), tr("Translucide", "Translucent")];
        let sel = C.iter().position(|c| *c == actuelle).unwrap_or(0);
        self.segmented(p, x, y, w, tr("Couleur", "Color"), &noms, sel, |i| Box::new(move |c: &mut Config| poser(c, C[i])));
    }

    fn segmented(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, opts: &[&str], sel: usize, make: impl Fn(usize) -> Box<dyn Fn(&mut Config)>) {
        let s = self.scale;
        self.label(x, *y, label, 14.0, p.text);
        *y += 26.0 * s;
        let n = opts.len() as f32;
        let gap = 6.0 * s;
        let bw = (w - gap * (n - 1.0)) / n;
        let bh = 38.0 * s;
        for (i, o) in opts.iter().enumerate() {
            let r = (x + i as f32 * (bw + gap), *y, bw, bh);
            if i == sel {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 8.0 * s, p.accent, 0.95);
            } else {
                let hot = self.hot(r);
                self.card(p, r, hot);
            }
            let col = if i == sel { [255, 255, 255] } else { p.text };
            let fs = 13.0 * s;
            let tw = self.text.measure(o, fs);
            let all = |_: i32, _: i32| true;
            self.text.draw(&mut self.canvas, r.0 + (r.2 - tw) / 2.0, r.1 + (bh - fs * 1.3) / 2.0, o, fs, col, 1.0, &all);
            self.hits.push(Hit { r, act: Act::Set(make(i)) });
        }
        *y += bh + 24.0 * s;
    }

    fn toggle(&mut self, p: &Pal, x: f32, y: &mut f32, w: f32, label: &str, desc: &str, on: bool, act: Act) {
        let s = self.scale;
        let r = (x, *y, w, 58.0 * s);
        let hot = self.hot(r);
        self.card(p, r, hot);
        self.label(x + 16.0 * s, *y + 12.0 * s, label, 14.0, p.text);
        self.label(x + 16.0 * s, *y + 32.0 * s, desc, 12.0, p.sub);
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
        *y += r.3 + 10.0 * s;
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
    fn button_row(&mut self, p: &Pal, x: f32, y: &mut f32, list: &[(&str, Act)]) {
        let s = self.scale;
        let mut bx = x;
        let y0 = *y;
        for (label, act) in list {
            let act = match act {
                Act::Enclos(c) => Act::Enclos(*c),
                Act::Widget(c) => Act::Widget(*c),
                _ => continue,
            };
            let mut yy = y0;
            let fs = 13.0 * s;
            let tw = self.text.measure(label, fs);
            self.button(p, bx, &mut yy, label, act);
            bx += tw + 36.0 * s + 8.0 * s;
        }
        *y = y0 + 36.0 * s + 18.0 * s;
    }

    /// Champ de texte (cliquer ouvre une vraie zone de saisie par-dessus).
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
        let Some(h) = self.hits.get(i) else { return false };
        match &h.act {
            Act::Tab(t) => {
                self.tab = *t;
                self.scroll = 0.0;
                self.saisie = None;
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
                config::reset();
                true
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
                    config::update(|c| c.accueil_fait = true);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Dessine chaque onglet hors écran :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_reglages -- --ignored`
    #[test]
    #[ignore]
    fn rendu_reglages() {
        crate::sysinfo::start_perf();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        for tab in (0..9).chain([ACCUEIL]) {
            let mut u = Ui {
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
            };
            let pal = palette();
            let [r, g, b] = pal.solid;
            u.canvas.px.fill(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
            u.draw_sidebar(&pal);
            u.draw_content(&pal);
            crate::render::enregistrer(&u.canvas, &format!("reglages{tab}"));
        }
    }

    /// Taper une ville, valider, puis en choisir une autre (en ligne, dossier d'essai) :
    /// `FERRISDESK_RENDU=dossier cargo test --release saisie_ville -- --ignored`
    #[test]
    #[ignore]
    fn saisie_ville() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| (c.ilot_meteo, c.meteo_ville) = (true, String::new()));
        let mut u = Ui {
            hwnd: HWND::default(),
            scale: 1.0,
            glass: false,
            canvas: Canvas::new(W as i32, H as i32),
            surface: unsafe { Surface::new(1, 1) },
            text: Text::new(),
            tab: 3,
            hits: Vec::new(),
            hover: None,
            drag: None,
            scroll: 0.0,
            content_h: 0.0,
            saisie: None,
            viser_ville: true,
        };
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
