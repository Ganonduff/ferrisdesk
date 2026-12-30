//! L'îlot : une pilule (ou une encoche, ou une barre) en haut de l'écran,
//! qui montre l'heure, le morceau en cours, la batterie, un minuteur, l'étagère...
//! Au clic, il s'ouvre en un panneau à onglets :
//! - Heure : grande heure, date, prochains événements et calendrier ;
//! - Lecture : morceau en cours (pochette, lecture/pause), volume, épinglage dans la pilule ;
//! - Notifications de Windows : les lire, ouvrir leur appli, les effacer (notifs.rs) ;
//! - Minuteur : compte à rebours, Pomodoro, chronomètre ;
//! - Étagère : fichiers déposés sur l'îlot, à rouvrir ou à glisser ailleurs ;
//! - Presse-papiers : ce qui a été copié (copies.rs), à chercher, coller, épingler ou glisser ;
//! - Contrôles : Wi-Fi, Bluetooth, mode sombre, luminosité, capture, verrouillage.
//!
//! Comme le rabat, c'est une fenêtre transparente dessinée à la main
//! (UpdateLayeredWindow) : les pixels transparents laissent passer les clics.
//! Les changements de taille suivent un ressort, pour un mouvement souple.

use std::ffi::c_void;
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

use std::collections::HashMap;
use std::sync::Arc;

use crate::bureaux;
use crate::copies::{self, Contenu, Copie, Filtre};
use crate::config::{self, Effet, Couleur, DockCote, IlotPosition, IlotStyle};
use crate::extras::{self, Controls, Mode, Timer, TimerEvent};
use crate::i18n::{langue, tr};
use crate::media::{self, Cmd, Media};
use crate::logiciels::{self, Statut};
use crate::notifs::{self, Notif};
use crate::render::{Canvas, Image, Text};
use crate::{ecrans, reglages, stash, trayhost, Surface};

/// Le morceau en cours a changé (envoyé par le fil de media.rs).
pub const WM_ISLAND_MEDIA: u32 = WM_APP + 9;
/// L'état du Wi-Fi / Bluetooth / luminosité a été relu.
const WM_ISLAND_CTRL: u32 = WM_APP + 10;
/// Les notifications ont changé ; wparam = celle qui vient d'arriver, ou 0.
const WM_ISLAND_NOTIF: u32 = WM_APP + 11;
/// Ouvrir les réglages sur le champ de la ville (hors d'un `with`).
const WM_ISLAND_VILLE: u32 = WM_APP + 12;
/// Ouvrir les réglages de Ferrisdesk (hors d'un `with`).
const WM_ISLAND_REGLAGES: u32 = WM_APP + 13;
/// L'état des mises à jour a changé.
const WM_ISLAND_MAJ: u32 = WM_APP + 14;
/// L'historique du presse-papiers a changé ; wparam = la nouvelle copie, ou 0.
const WM_ISLAND_COPIE: u32 = WM_APP + 15;
const WM_ISLAND_CLOSE: u32 = WM_APP + 20;
/// Nouvelles de l'Explorateur sur la place réservée par la barre.
const WM_ISLAND_PLACE: u32 = WM_APP + 21;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const ANIM_TIMER: usize = 1;
const CLOCK_TIMER: usize = 2;
/// Attend que la fenêtre d'avant ait repris le clavier, pour y coller.
const COLLER_TIMER: usize = 3;
const SHELF_MAX: usize = 30;
/// Durée de l'annonce d'une nouvelle notification dans la pilule.
const ANNONCE_MS: u128 = 6000;
/// Durée de la proposition d'épingler une appli du menu Démarrer.
const PROPOSEE_MS: u128 = 8000;
/// Durée d'une image copiée sous l'îlot.
const IMAGE_MS: u128 = 7000;

// Numéros des onglets.
const P_LECTURE: u8 = 0;
const P_MINUTEUR: u8 = 1;
const P_ETAGERE: u8 = 2;
pub const P_PRESSE: u8 = 3;
const P_CONTROLES: u8 = 4;
const P_APPLIS: u8 = 5;
const P_METEO: u8 = 6;
const P_MAJ: u8 = 7;
pub const P_NOTIFS: u8 = 8;
const P_CACHEES: u8 = 9;
const P_HEURE: u8 = 10;
const P_BUREAUX: u8 = 11;
const P_ACCUEIL: u8 = 12;

type R4 = (f32, f32, f32, f32);

// Icônes : rangées sous leur caractère de la police de Windows, dessinées par `traits`.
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
const IC_MAJ: char = '\u{E895}';
const IC_NOTIF: char = '\u{EA8F}';
const IC_HEURE: char = '\u{E787}';
const IC_CACHEES: char = '\u{E70E}';
const IC_BUREAUX: char = '\u{E7C4}';
const IC_EPINGLE: char = '\u{E718}';
const IC_MASQUER: char = '\u{ED1A}';
const IC_FERMER: char = '\u{E711}';
const IC_LOUPE: char = '\u{E721}';
const IC_TEXTE: char = '\u{E8D2}';
const IC_LIEN: char = '\u{E71B}';
const IC_IMAGE: char = '\u{E91B}';
const IC_FICHIER: char = '\u{E8A5}';
const IC_ACCUEIL: char = '\u{E80F}';
const IC_MICRO: char = '\u{E720}';
const IC_CAMERA: char = '\u{E714}';
const IC_TOUT: char = '\u{E8FD}';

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
    /// Une copie de l'historique : la coller, l'épingler, la retirer.
    Copie(u64),
    CopieEpingler(u64),
    CopieRetirer(u64),
    CopieFiltre(Filtre),
    CopieChercher,
    CopiesVider,
    /// L'image qui vient d'être copiée, sous l'îlot.
    ImageCopiee(u64),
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
    /// Icône de la zone de notification (appli cachée).
    Notif(usize),
    /// Clic sur un élément de la pilule : ouvre son onglet (ou replie s'il est déjà ouvert).
    Ouvrir(u8),
    Mois(i32),
    /// Bureaux virtuels : y aller, en fermer un, en ajouter un.
    Bureau(usize),
    BureauFermer(usize),
    BureauNouveau,
    /// Montrer ou non le morceau en cours dans l'îlot replié.
    EpinglerMedia,
    /// Notification de Windows (son identifiant) : ouvrir l'appli, l'effacer.
    NotifOuvrir(u32),
    NotifRetirer(u32),
    NotifsVider,
    NotifsAcces,
    Ville,
    /// Mesures de performances de la pilule : ouvre le Gestionnaire des tâches.
    Taches,
    /// Micro ou caméra en cours : ouvre leurs réglages dans Windows.
    Temoin,
    /// Mises à jour : une appli (voir `Appli::cle`), toutes, chercher, ouvrir Windows Update.
    MajUne(u32),
    MajTout,
    MajChercher,
    MajWindows,
    /// Abandonner celle en cours ; ne plus proposer une appli, ou de nouveau ; voir les masquées.
    MajPasser,
    MajMasquer(u32),
    MajRemettre(u32),
    MajVueMasquees,
    /// Nombre de mises à jour dans l'îlot replié, ou pas.
    EpinglerMaj,
    /// L'appli du menu Démarrer proposée sous l'îlot : choisir où l'épingler.
    Proposee,
}

/// Un seul mot qui mélange au moins trois sortes de caractères.
fn ressemble_mot_de_passe(t: &str) -> bool {
    let t = t.trim();
    let n = t.chars().count();
    let sortes = [t.chars().any(char::is_lowercase), t.chars().any(char::is_uppercase), t.chars().any(|c| c.is_ascii_digit()), t.chars().any(|c| c.is_ascii_punctuation())];
    (6..=128).contains(&n) && !t.contains(char::is_whitespace) && sortes.into_iter().filter(|s| *s).count() >= 3
}

/// Une ligne de l'accueil.
enum Resume {
    Minuteur,
    Lecture,
    /// Dans combien de jours, l'heure, le titre.
    Rendezvous(i64, Option<(u32, u32)>, String),
    Notification(Notif),
    Copie(copies::Copie),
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

/// Appli épinglée qu'on déplace, Ctrl enfoncé.
#[derive(Clone)]
struct Deplace {
    id: String,
    /// Dans la pilule (autour de l'heure), sinon dans l'onglet Applis.
    pilule: bool,
    x: f32,
    y: f32,
}

/// Ce que montre la languette sous l'îlot.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Languette {
    Volume,
    Annonce,
    Proposee,
    Image,
    Temoin,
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
    /// Ses fonds, là où va le verre flou (voir verre.rs).
    formes: Vec<crate::verre::Forme>,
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
    /// Image qui vient d'être copiée, et depuis quand.
    image_copiee: Option<(Instant, u64)>,
    /// Onglet Presse-papiers : ce qu'on cherche, le genre montré, la ligne choisie au clavier,
    /// la première ligne visible.
    cherche: String,
    filtre: Filtre,
    presse_choix: usize,
    presse_defil: usize,
    /// L'îlot a pris le clavier ; à qui le rendre.
    saisie: bool,
    avant: isize,
    /// Fenêtre où coller, dès qu'elle est prête.
    coller: Option<(isize, Instant)>,
    /// Notification annoncée dans la pilule, et depuis quand.
    annonce: Option<(Instant, Notif)>,
    /// Appli du menu Démarrer de Windows qu'on propose d'épingler (son identifiant).
    proposee: Option<(Instant, String)>,
    /// Première notification affichée dans l'onglet (défilement à la molette).
    notif_defil: usize,
    /// Idem pour les mises à jour.
    maj_defil: usize,
    /// Idem pour l'onglet Applis, en rangées.
    applis_defil: usize,
    /// Onglet Bureaux : ce qui a défilé (et où ça va), leurs fenêtres, les icônes de celles-ci.
    bureaux_x: f32,
    bureaux_but: f32,
    bureaux_fen: Vec<Vec<bureaux::Fenetre>>,
    /// Leurs images en direct, posées par-dessus à chaque dessin.
    bureaux_direct: crate::bureaux_vue::Rangee,
    fen_icones: HashMap<isize, Option<Arc<Image>>>,
    /// L'onglet montre les applis masquées.
    maj_masquees: bool,
    /// Mois affiché par le calendrier (0 = actuel).
    mois: i32,
    vol: (f32, bool),
    media: Media,
    hidden: bool,
    /// Ouvert par un raccourci : il se montre même devant une appli en plein écran.
    demande: bool,
    /// Nombre de mesures de performances qui tiennent dans l'îlot replié.
    perf_max: usize,
    /// Les chiffres du PC montrés en dernier, et les images sautées pendant que seuls les cercles bougent.
    perf_vu: String,
    perf_saut: u8,
    /// Une fenêtre est maximisée sur cet écran.
    maximisee: bool,
    /// Rangé en haut de l'écran : 0 = visible, 1 = sorti de l'écran.
    rentre: f32,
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
    deplace: Option<Deplace>,
    /// Un de nos menus est ouvert : l'îlot ne bouge pas en attendant.
    menu: bool,
    /// Languette sous l'îlot (volume, notification) : hauteur et largeur animées.
    langue_h: Spring,
    langue_w: Spring,
    langue: Languette,
    /// Forme « barre » : la bande de l'écran que Windows garde libre pour elle.
    reserve: Option<RECT>,
    /// Dernière fenêtre sortie de sous la barre, et où elle était : si elle y revient d'elle-même,
    /// on n'insiste pas.
    sortie: Option<(isize, RECT, Instant, u32)>,
    /// Passages de `verifier_place` depuis la dernière réservation.
    essais: u32,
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

/// Windows va montrer sa barre de volume : l'îlot la remplace s'il est visible. `touche` :
/// une touche de volume vient de servir ; sinon, il faut que le volume ait changé.
pub fn prendre_volume(touche: bool) -> bool {
    let Some(vol) = media::volume() else { return false };
    let mut pris = false;
    chacun(|i| {
        let change = (i.vol.0 - vol.0).abs() > 0.004 || i.vol.1 != vol.1;
        i.vol = vol;
        // Ouvert sur un autre onglet, il ne montrerait pas le volume.
        if i.hidden || !(touche || change) || (i.expanded && i.page != P_LECTURE) {
            return;
        }
        i.vol_flash = Some(Instant::now());
        i.signaler(1500);
        pris |= i.chef;
    });
    pris
}

/// L'îlot principal est-il visible et prêt à annoncer une notification ?
pub fn peut_annoncer() -> bool {
    let mut oui = false;
    chacun(|i| oui |= i.chef && !i.hidden && !i.expanded);
    oui
}

/// Ouvre l'onglet Notifications de l'îlot (celui de l'écran de la souris). Faux si
/// l'îlot ou ses notifications sont désactivés.
pub fn ouvrir_notifs() -> bool {
    ouvrir(Some(P_NOTIFS), false)
}

/// Ouvre l'îlot de l'écran où est la souris, sur cette page (`None` : celle d'avant).
/// `bascule` : s'il y est déjà, il se referme. Faux si l'îlot ou cette page sont désactivés.
pub fn ouvrir(page: Option<u8>, bascule: bool) -> bool {
    let tous = ilots();
    if !config::get().ilot || tous.is_empty() {
        return false;
    }
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    let ici = IL.with(|s| s.try_borrow().ok().and_then(|g| g.iter().find(|i| unsafe { PtInRect(&i.mon, p) }.as_bool()).map(|i| i.hwnd)));
    let h = ici.unwrap_or(tous[0]);
    let _p = pour(h);
    let ouvert = with(|i| {
        let page = page.unwrap_or(if i.expanded { i.page } else { i.page_ouverture() });
        if !i.pages().iter().any(|x| x.0 == page) {
            return false;
        }
        if bascule && i.expanded && i.page == page {
            i.expanded = false;
            i.left_at = Some(Instant::now());
            i.start_anim();
            return true;
        }
        i.page = page;
        i.annonce = None;
        i.preparer();
        i.demande = true;
        i.hold_open(8);
        i.slow_tick(); // il était peut-être caché par une appli en plein écran
        true
    })
    .unwrap_or(false);
    if with(|i| i.expanded && i.page == P_PRESSE) == Some(true) {
        prendre_clavier(h); // pour chercher et choisir sans la souris
    }
    ouvert
}

/// Repasse devant les autres fenêtres « toujours visibles ».
pub(crate) fn remonter() {
    for h in ilots() {
        unsafe {
            let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// Les icônes de la zone de notification ont changé (onglet Applis cachées).
pub fn icones_changees() {
    chacun(|i| {
        if i.expanded && i.page == P_CACHEES {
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

/// Le bureau virtuel actuel ou leur liste a changé.
pub fn bureaux_changes() {
    if config::get().ilot_bureaux {
        chacun(|i| {
            if i.expanded && i.page == P_BUREAUX {
                i.lire_bureaux();
            }
            i.start_anim();
        });
    }
}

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
        crate::temoin::suivre();
        notifs::start(h, WM_ISLAND_NOTIF);
        logiciels::ecouter(h, WM_ISLAND_MAJ);
        crate::sysinfo::start_perf();
        crate::sysinfo::start_meteo();
    }
    chacun(|i| {
        i.chef = Some(i.hwnd) == chef;
        i.update_clip_listener();
        i.relayout();
        i.reserver();
        i.start_anim();
    });
}

/// Le dock de cet écran se montre, se cache ou change de côté.
pub fn suivre_dock(ecran: &str) {
    chacun(|i| {
        if i.ecran == ecran {
            i.placer(i.canvas.w, i.canvas.h);
            unsafe {
                let _ = SetWindowPos(i.hwnd, HWND::default(), i.win.0, i.win.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            i.reserver();
        }
    });
}

/// L'Explorateur a redémarré : il a oublié la place de la barre.
pub fn explorer_restarted() {
    chacun(|i| {
        noter_reserve(&i.ecran, None);
        i.reserve = None;
        i.reserver();
    });
}

/// Un dock en haut va réserver sa place, au-dessus de la barre : elle rend la sienne le temps de
/// `f`, sinon Windows les compterait dans le mauvais ordre.
pub fn ceder_la_place(ecran: &str, f: impl FnOnce()) {
    chacun(|i| {
        if i.ecran == ecran {
            i.rendre_place();
        }
    });
    f();
    chacun(|i| {
        if i.ecran == ecran {
            i.reserver();
        }
    });
}

/// La barre garde-t-elle sa place, comme la barre des tâches ? Pas si elle se range d'elle-même :
/// les fenêtres changeraient sans cesse de taille.
pub fn garde_sa_place(c: &config::Config) -> bool {
    c.ilot && c.ilot_style == IlotStyle::Barre && !c.ilot_auto && !c.ilot_ligne
}

thread_local! {
    /// La bande réservée sur chaque écran.
    static RESERVES: RefCell<std::collections::HashMap<String, RECT>> = Default::default();
}

fn noter_reserve(ecran: &str, r: Option<RECT>) {
    RESERVES.with(|m| match r {
        Some(r) => m.borrow_mut().insert(ecran.to_string(), r),
        None => m.borrow_mut().remove(ecran),
    });
}

/// Le haut de l'espace de travail, sans compter notre propre barre : un dock en haut se met
/// au-dessus d'elle, il ne doit pas se pousser à cause d'elle.
pub fn haut_sans_barre(e: &ecrans::Ecran) -> i32 {
    let prise = RESERVES.with(|m| m.borrow().get(&e.cle).is_some_and(|r| e.travail.top >= r.bottom));
    if prise { e.rect.top } else { e.travail.top }
}

/// Où mettre une fenêtre dont le haut est caché par la barre (`bas` : le bas de la barre,
/// `fond` : celui de l'espace de travail). Elle descend, et raccourcit si elle peut et si elle
/// ne tient plus.
fn descendre(r: &RECT, bas: i32, fond: i32, raccourcir: bool) -> Option<RECT> {
    if r.top >= bas || r.bottom <= r.top {
        return None;
    }
    let mut n = RECT { top: bas, bottom: bas + r.bottom - r.top, ..*r };
    if raccourcir && r.bottom <= fond && n.bottom > fond && fond - bas > 200 {
        n.bottom = fond;
    }
    Some(n)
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
    if let Some(mut i) = retire {
        unsafe {
            if i.clip_listening {
                let _ = RemoveClipboardFormatListener(h);
            }
            i.rendre_place();
            crate::glisser::refuser(h);
            crate::verre::retirer(h);
            crate::bureaux_vue::direct_cacher(h, true);
            let _ = DestroyWindow(h);
        }
    }
}

impl Island {
    fn nouveau(hwnd: HWND, ecran: &str) -> Self {
        let shelf = extras::shelf_load();
        let shelf_items = shelf.iter().map(|p| stash::load_item(p.clone())).collect();
        // Un minuteur peut déjà tourner sur un autre écran.
        let (timer, timer_done) = IL.with(|s| s.borrow().first().map(|i| (i.timer.clone(), i.timer_done))).unwrap_or_default();
        Self {
            hwnd,
            ecran: ecran.to_string(),
            chef: false,
            k: 1.0,
            mon: RECT::default(),
            win: (0, 0, 1, 1),
            canvas: Canvas::new(1, 1),
            surface: unsafe { Surface::new(1, 1) },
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
            image_copiee: None,
            cherche: String::new(),
            filtre: Filtre::Tout,
            presse_choix: 0,
            presse_defil: 0,
            saisie: false,
            avant: 0,
            coller: None,
            annonce: None,
            proposee: None,
            notif_defil: 0,
            maj_defil: 0,
            applis_defil: 0,
            bureaux_x: 0.0,
            bureaux_but: 0.0,
            bureaux_fen: Vec::new(),
            bureaux_direct: Default::default(),
            fen_icones: HashMap::new(),
            maj_masquees: false,
            mois: 0,
            vol: media::volume().unwrap_or((0.5, false)),
            media: media::current(),
            hidden: false,
            demande: false,
            perf_max: usize::MAX,
            perf_vu: String::new(),
            perf_saut: 0,
            maximisee: false,
            rentre: 0.0,
            formes: Vec::new(),
            clock: String::new(),
            page: P_HEURE,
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
            deplace: None,
            menu: false,
            langue_h: Spring::default(),
            langue_w: Spring::default(),
            langue: Languette::Volume,
            reserve: None,
            sortie: None,
            essais: 0,
        }
    }
}

pub(crate) fn create(ecran: &str) {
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
        crate::glisser::accepter(hwnd, windows::Win32::System::Ole::DROPEFFECT_LINK, None);
        let isl = Island::nouveau(hwnd, ecran);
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
        // Fenêtre qui couvre tout l'écran (vidéo, navigateur en F11, jeux fenêtrés...) : celle du
        // premier plan si elle est ici, sinon la première de cet écran (on peut travailler
        // sur un écran pendant qu'une vidéo joue sur l'autre).
        let fg = GetForegroundWindow();
        let ici = |h: HWND| {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
            mi.rcMonitor == *mon
        };
        if !fg.is_invalid() && ici(fg) {
            let mut cls = [0u16; 32];
            let n = GetClassNameW(fg, &mut cls);
            let c = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
            return c != "Progman" && c != "WorkerW" && !c.starts_with("Ferrisdesk") && couvre(fg, mon);
        }
        // (Sans les surcouches transparentes : NVIDIA, Discord…)
        let surcouche = WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0;
        crate::dock::app_windows_recentes()
            .into_iter()
            .find(|h| !IsIconic(*h).as_bool() && GetWindowLongW(*h, GWL_EXSTYLE) as u32 & surcouche == 0 && ici(*h))
            .is_some_and(|h| couvre(h, mon))
    }
}

/// Cette fenêtre est-elle en plein écran sur `mon` ? Une fenêtre simplement agrandie (avec
/// sa barre de titre) ne l'est pas, mais un navigateur passé de « agrandi » à « plein
/// écran » reste marqué comme agrandi : c'est sa barre de titre et sa taille qui décident.
unsafe fn couvre(h: HWND, mon: &RECT) -> bool {
    let mut r = RECT::default();
    let _ = GetWindowRect(h, &mut r);
    if r.left > mon.left || r.top > mon.top || r.right < mon.right || r.bottom < mon.bottom {
        return false;
    }
    let sans_titre = GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0;
    sans_titre && (!IsZoomed(h).as_bool() || r == *mon)
}

// ---------------------------------------------------------------------------
// Couleurs

pub(crate) struct Look {
    pub bg: [u8; 3],
    pub alpha: f32,
    pub fg: [u8; 3],
    accent: [u8; 3],
    pub effet: Effet,
    /// Ce qui reste du fond, de 0 à 1 (voir `config::reste`).
    pub reste: f32,
}

impl Look {
    /// Opacité d'un fond qui doit rester lisible : au moins `min`, sauf si on veut voir à travers.
    fn au_moins(&self, min: f32) -> f32 {
        if self.effet == Effet::Teinte { self.alpha.max(min * self.reste) } else { self.alpha }
    }
}

fn look() -> Look {
    let c = config::get();
    look_de(c.ilot_couleur, c.ilot_opacite, c.ilot_effet, c.ilot_transparence)
}

/// Les couleurs d'un fond (îlot ou dock) et de ce qui s'écrit dessus.
pub(crate) fn look_de(couleur: Couleur, opacite: u32, effet: Effet, transparence: u32) -> Look {
    let (reste, blanc) = (config::reste(transparence), [255, 255, 255]);
    // « Plein » suit l'opacité telle quelle, comme avant les effets. Jamais tout à fait rien :
    // Windows laisserait passer les clics.
    let a = if effet == Effet::Teinte { opacite as f32 / 100.0 } else { effet.voile(opacite) };
    let alpha = (a * reste).max(1.5 / 255.0);
    match couleur {
        // Noir pur : l'encoche se confond avec le bord de l'écran.
        Couleur::Noir => Look { bg: [0, 0, 0], alpha, fg: blanc, accent: reglages::accent(), effet, reste },
        Couleur::Graphite | Couleur::Clair => Look { bg: couleur.rgb(), alpha, fg: couleur.texte(), accent: reglages::accent(), effet, reste },
        // Sur un fond coloré, la couleur d'accent se verrait mal.
        _ => Look { bg: couleur.rgb(), alpha, fg: blanc, accent: blanc, effet, reste },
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
        if want {
            copies::reglages();
        }
        unsafe {
            if want && !self.clip_listening {
                self.clip_listening = AddClipboardFormatListener(self.hwnd).is_ok();
                copies::charger(self.hwnd, WM_ISLAND_COPIE);
            } else if !want && self.clip_listening {
                let _ = RemoveClipboardFormatListener(self.hwnd);
                self.clip_listening = false;
                if !garder {
                    copies::arreter();
                }
            }
        }
    }

    /// Onglets du panneau (selon les options).
    fn pages(&self) -> Vec<(u8, char)> {
        let cfg = config::get();
        // Les plus consultés d'abord.
        let mut v = Vec::new();
        if cfg.ilot_accueil {
            v.push((P_ACCUEIL, IC_ACCUEIL));
        }
        if cfg.ilot_notifs {
            v.push((P_NOTIFS, IC_NOTIF));
        }
        if cfg.ilot_meteo {
            v.push((P_METEO, IC_CLOUD));
        }
        v.extend([(P_HEURE, IC_HEURE), (P_APPLIS, IC_APPS), (P_LECTURE, IC_HOME), (P_MINUTEUR, IC_TIMER)]);
        if cfg.ilot_etagere {
            v.push((P_ETAGERE, IC_SHELF));
        }
        if cfg.ilot_presse {
            v.push((P_PRESSE, IC_CLIP));
        }
        if cfg.ilot_bureaux {
            v.push((P_BUREAUX, IC_BUREAUX));
        }
        // Les applis cachées de la zone de notification, quand le dock ne les montre pas.
        if trayhost::running() && !(cfg.dock && cfg.dock_zone) {
            v.push((P_CACHEES, IC_CACHEES));
        }
        // (Le Store ne veut pas d'une appli qui en installe d'autres.)
        if !crate::magasin::oui() {
            v.push((P_MAJ, IC_MAJ));
        }
        v.push((P_CONTROLES, IC_CTRL));
        v
    }

    /// L'onglet montré quand on ouvre l'îlot sans rien viser.
    fn page_ouverture(&self) -> u8 {
        if config::get().ilot_accueil { P_ACCUEIL } else { self.page }
    }

    /// Calcule l'écran, l'échelle et la place de la fenêtre.
    fn relayout(&mut self) {
        let cfg = config::get();
        let Some(e) = ecrans::par_cle(&self.ecran) else { return };
        self.k = e.echelle * cfg.ilot_taille as f32 / 100.0;
        self.mon = e.rect;
        let k = self.k;
        let mw = self.mon.right - self.mon.left;
        let (w, h) = if cfg.ilot_style == IlotStyle::Barre { (mw, (356.0 * k) as i32) } else { ((560.0 * k) as i32, (326.0 * k) as i32) };
        self.placer(w, h);
    }

    /// Le dock peut être au même endroit (en haut, ou du même côté) : l'îlot se pousse.
    fn a_cote_du_dock(&self, x: i32) -> (i32, i32) {
        let cfg = config::get();
        let (cote, n) = crate::dock::place_prise(&self.ecran);
        let dx = match (cote, cfg.ilot_position) {
            _ if cfg.ilot_style == IlotStyle::Barre => 0,
            (DockCote::Gauche, IlotPosition::Gauche) => n,
            (DockCote::Droite, IlotPosition::Droite) => -n,
            _ => 0,
        };
        (x + dx, self.mon.top + if cote == DockCote::Haut { n } else { 0 })
    }

    /// Donne à la fenêtre cette taille, à la place choisie sur l'écran.
    fn placer(&mut self, w: i32, h: i32) {
        let (cfg, k) = (config::get(), self.k);
        let mw = self.mon.right - self.mon.left;
        let x = if cfg.ilot_style == IlotStyle::Barre {
            self.mon.left
        } else {
            match cfg.ilot_position {
                IlotPosition::Gauche => self.mon.left + (16.0 * k) as i32,
                IlotPosition::Centre => self.mon.left + (mw - w) / 2,
                IlotPosition::Droite => self.mon.right - w - (16.0 * k) as i32,
            }
        };
        let (x, y) = self.a_cote_du_dock(x);
        self.win = (x, y, w, h);
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
    }

    fn rendre_place(&mut self) {
        if self.reserve.take().is_some() {
            noter_reserve(&self.ecran, None);
            trayhost::appbar(ABM_REMOVE, &mut APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: self.hwnd, ..Default::default() });
        }
    }

    /// Forme « barre » : Windows lui garde sa place en haut de l'écran, comme à une barre des
    /// tâches. Une fenêtre agrandie s'arrête alors dessous, avec ses boutons.
    fn reserver(&mut self) {
        if self.hwnd.is_invalid() {
            return; // essais hors écran
        }
        let cfg = config::get();
        let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: self.hwnd, uCallbackMessage: WM_ISLAND_PLACE, uEdge: ABE_TOP, ..Default::default() };
        unsafe {
            if !garde_sa_place(&cfg) {
                return self.rendre_place();
            }
            // Un dock qui se cache tout seul passe par-dessus : il ne compte pas.
            let haut = if cfg.dock_auto { self.mon.top } else { self.win.1 };
            let h = self.collapsed_h().round() as i32;
            let voulu = RECT { top: haut, bottom: haut + h, ..self.mon };
            if self.reserve == Some(voulu) {
                return;
            }
            if self.reserve.is_none() {
                trayhost::appbar(ABM_NEW, &mut abd);
            }
            // Noté avant : Windows nous prévient du changement pendant l'appel.
            self.reserve = Some(voulu);
            self.essais = 0;
            noter_reserve(&self.ecran, Some(voulu));
            abd.rc = voulu;
            trayhost::appbar(ABM_QUERYPOS, &mut abd);
            abd.rc.bottom = abd.rc.top + h;
            let ok = trayhost::appbar(ABM_SETPOS, &mut abd);
            crate::journal::log(&format!("Barre : place demandée de {} à {}, obtenue de {} à {} ({ok})", voulu.top, voulu.bottom, abd.rc.top, abd.rc.bottom));
            for f in crate::dock::app_windows() {
                self.degager(f);
            }
        }
    }

    /// Windows a-t-il vraiment réduit l'espace de travail ? Sinon, le journal le dit.
    fn verifier_place(&mut self) {
        let Some(b) = self.reserve else { return };
        let travail = ecrans::place_libre(&self.mon).1;
        self.essais = self.essais.saturating_add(1);
        // (Au deuxième passage : Windows a eu le temps de finir.)
        if self.essais == 2 && travail.top < b.bottom {
            crate::journal::log(&format!("Barre : Windows n'a pas gardé la place (haut de l'espace : {}, barre jusqu'à {})", travail.top, b.bottom));
        }
    }

    /// Sort cette fenêtre de sous la barre : sa barre de titre serait impossible à attraper.
    unsafe fn degager(&mut self, h: HWND) {
        let Some(b) = self.reserve else { return };
        let (hmon, travail) = ecrans::place_libre(&self.mon);
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        // (Sans barre de titre : un jeu, une incrustation… à laisser où elle est.)
        let agrandie = IsZoomed(h).as_bool();
        if (style & WS_CAPTION.0 != WS_CAPTION.0 && !agrandie) || IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool() || ecrans::de_fenetre(h) != hmon {
            return;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        let couvre = |r: &RECT| r.left <= self.mon.left && r.top <= self.mon.top && r.right >= self.mon.right && r.bottom >= self.mon.bottom;
        let n = if agrandie {
            // Ses bords débordent de l'écran : seule sa partie visible compte. Si elle couvre
            // tout l'écran, c'est un plein écran.
            let mut v = r;
            let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS, &mut v as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32);
            let sous = b.bottom - v.top;
            (sous > 1 && !couvre(&v) && v.bottom - b.bottom > 200).then(|| RECT { top: r.top + sous, ..r })
        } else if couvre(&r) {
            None
        } else {
            descendre(&r, b.bottom, travail.bottom, style & WS_THICKFRAME.0 != 0)
        };
        let Some(n) = n else { return };
        // Une appli qui remonte aussitôt d'elle-même est laissée tranquille un moment.
        let fois = match self.sortie {
            Some((f, d, t, fois)) if f == h.0 as isize && d == r && t.elapsed().as_secs() < 30 => fois + 1,
            _ => 1,
        };
        if fois > 4 {
            return;
        }
        self.sortie = Some((h.0 as isize, r, Instant::now(), fois));
        let _ = SetWindowPos(h, HWND::default(), n.left, n.top, n.right - n.left, n.bottom - n.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }

    /// Replié, l'îlot peut être plus large que le panneau (beaucoup de mesures, d'applis
    /// épinglées…) : la fenêtre s'agrandit, sinon ses bords arrondis seraient coupés.
    fn elargir(&mut self) {
        let barre = self.style() == IlotStyle::Barre;
        // Un onglet plus haut que les autres : la fenêtre s'agrandit le temps de le montrer.
        let base = (if barre { 356.0 } else { 326.0 } * self.k) as i32;
        let page = ((self.expanded_size().1 + if barre { 56.0 } else { 26.0 } * self.k) as i32).max(base);
        if self.expanded && self.canvas.h < page {
            self.placer(self.canvas.w, page);
        } else if !self.expanded && self.open.x < 1.0 && self.h.x < 60.0 * self.k && self.canvas.h > base {
            self.placer(self.canvas.w, base);
        }
        if barre {
            return;
        }
        let marge = 28.0 * self.k; // congés de l'encoche et rebond du ressort
        let voulu = (self.target().0.max(self.w.x) + marge).ceil() as i32;
        if voulu > self.canvas.w {
            // Un peu plus que nécessaire, pour ne pas recommencer à chaque chiffre.
            let max = self.mon.right - self.mon.left - (32.0 * self.k) as i32;
            let w = (voulu + (40.0 * self.k) as i32).min(max);
            if w > self.canvas.w {
                self.placer(w, self.canvas.h);
            }
        }
    }

    /// Les mesures affichées dans l'îlot replié (toutes, ou celles qui tiennent sur l'écran).
    fn tuiles_perf(&self) -> Vec<crate::perf::Tuile> {
        let mut t = crate::perf::tuiles(&config::get().perf_mesures, &crate::sysinfo::perf());
        t.truncate(self.perf_max);
        t
    }

    fn collapsed_h(&self) -> f32 {
        if self.style() == IlotStyle::Barre {
            30.0 * self.k
        } else {
            32.0 * self.k
        }
    }

    fn expanded_size(&self) -> (f32, f32) {
        // Le calendrier et la liste des notifications demandent plus de hauteur.
        let h = if self.page == P_ACCUEIL {
            let n = self.lignes_accueil().len() as f32;
            66.0 + 60.0 + n * 52.0
        } else if self.page == P_PRESSE { 392.0 } else if matches!(self.page, P_HEURE | P_NOTIFS | P_MAJ) { 300.0 } else if self.page == P_BUREAUX { 192.0 } else { 236.0 };
        (440.0 * self.k, h * self.k)
    }

    /// Éléments de la pilule repliée, avec leur largeur.
    fn items(&mut self) -> Vec<(u8, f32)> {
        let cfg = config::get();
        let k = self.k;
        let mut out = Vec::new();
        let clip_flash = self.clip_flash.is_some_and(|t| t.elapsed().as_millis() < 1500);
        if clip_flash {
            out.push((7u8, 20.0 * k + self.bold.measure(tr("Copié", "Copied"), 12.5 * k)));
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
        // À gauche de la date et de l'heure : la cloche, les applis épinglées, puis la météo.
        if cfg.ilot_notifs {
            let n = notifs::compte().0;
            out.push((10, 16.0 * k + if n > 0 { 4.0 * k + self.text.measure(&nombre(n), 12.0 * k) } else { 0.0 }));
        }
        for i in 0..nl.min(40) {
            out.push((100 + i as u8, 20.0 * k));
        }
        if cfg.ilot_meteo {
            if let Some(m) = crate::sysinfo::meteo() {
                out.push((8, 22.0 * k + self.bold.measure(&format!("{:.0}°", m.temp), 12.5 * k)));
            }
        }
        out.push((2, self.bold.measure(&clock, 13.0 * k)));
        for i in nl..self.pill_apps.len().min(40) {
            out.push((100 + i as u8, 20.0 * k));
        }
        if cfg.ilot_temoin {
            let u = crate::temoin::usage();
            let n = !u.micro.is_empty() as u32 + !u.camera.is_empty() as u32;
            if n > 0 {
                out.push((14, (18.0 * n as f32 - 2.0) * k));
            }
        }
        if cfg.ilot_bureaux {
            out.push((13, 20.0 * k));
        }
        if let Some(t) = &self.timer {
            let txt = if self.timer_done.is_some() { tr("Terminé", "Done").to_string() } else { t.text(false) };
            out.push((5, 22.0 * k + self.bold.measure(&txt, 12.5 * k)));
        }
        if cfg.ilot_etagere && !self.shelf.is_empty() {
            out.push((6, 20.0 * k + self.text.measure(&self.shelf.len().to_string(), 12.0 * k)));
        }
        if cfg.ilot_maj {
            let n = logiciels::etat().compte();
            out.push((12, 16.0 * k + if n > 0 { 4.0 * k + self.text.measure(&nombre(n), 12.0 * k) } else { 0.0 }));
        }
        if cfg.ilot_perf {
            self.perf_max = usize::MAX;
            let t = self.tuiles_perf();
            self.perf_max = t.len();
            if !t.is_empty() {
                out.push((9, crate::perf::largeur_ligne(&mut self.text, &t, k)));
            }
        }
        if cfg.ilot_batterie {
            if let Some((p, _)) = media::battery() {
                out.push((3, 24.0 * k + self.text.measure(&format!("{p}%"), 12.0 * k)));
            }
        }
        // Écran trop petit : les dernières mesures laissent la place.
        let ecran = (self.mon.right - self.mon.left) as f32;
        let barre = cfg.ilot_style == IlotStyle::Barre;
        while let Some(n) = out.iter().position(|i| i.0 == 9) {
            let largeur = |v: &[(u8, f32)], f: &dyn Fn(u8) -> bool| v.iter().filter(|i| f(i.0)).map(|i| i.1 + 14.0 * k).sum::<f32>();
            let tient = if barre {
                // À droite de l'heure, elle-même au milieu.
                let h = out.iter().position(|i| i.0 == 2).unwrap_or(0);
                let droite = largeur(&out, &|c| matches!(c, 3 | 5 | 6 | 9 | 12 | 13 | 14)) + largeur(&out[h..], &|c| c >= 100);
                droite + out[h].1 / 2.0 + 24.0 * k < ecran / 2.0
            } else {
                largeur(&out, &|_| true) + 100.0 * k < ecran
            };
            if tient {
                break;
            }
            self.perf_max -= 1;
            if self.perf_max == 0 {
                out.remove(n);
            } else {
                let t = self.tuiles_perf();
                out[n].1 = crate::perf::largeur_ligne(&mut self.text, &t, k);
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

    /// La languette à montrer sous l'îlot replié : contenu, largeur et hauteur.
    fn langue_voulue(&mut self) -> Option<(Languette, f32, f32)> {
        let k = self.k;
        if self.expanded {
            return None; // le panneau prend la place
        }
        if self.drag_vol || self.vol_flash.is_some_and(|t| t.elapsed().as_millis() < 1500) {
            return Some((Languette::Volume, 210.0 * k, 34.0 * k));
        }
        if let Some((_, id)) = self.proposee.clone().filter(|p| p.0.elapsed().as_millis() < PROPOSEE_MS) {
            let texte = self.app_name(&id);
            let texte = self.bold.measure(&texte, 12.5 * k).max(self.text.measure(texte_proposee(), 11.5 * k));
            return Some((Languette::Proposee, (66.0 * k + texte).clamp(170.0 * k, 330.0 * k), 46.0 * k));
        }
        if let Some(c) = self.image_copiee.filter(|a| a.0.elapsed().as_millis() < IMAGE_MS).and_then(|a| copies::une(a.1)) {
            let texte = self.bold.measure(&c.titre, 12.5 * k).max(self.text.measure(texte_image(), 11.5 * k));
            return Some((Languette::Image, 88.0 * k + texte, 56.0 * k));
        }
        if self.hover_act == Some(Act::Temoin) {
            let l = lignes_temoin();
            if !l.is_empty() {
                let texte = l.iter().map(|t| self.text.measure(t, 12.0 * k)).fold(0.0, f32::max);
                return Some((Languette::Temoin, (32.0 * k + texte).clamp(120.0 * k, 330.0 * k), (18.0 + 18.0 * l.len() as f32) * k));
            }
        }
        let (_, n) = self.annonce.as_ref().filter(|a| a.0.elapsed().as_millis() < ANNONCE_MS)?;
        let texte = self.bold.measure(&n.titre, 12.5 * k).max(self.text.measure(&n.texte, 11.5 * k));
        let h = if n.texte.is_empty() { 36.0 } else { 46.0 };
        Some((Languette::Annonce, (66.0 * k + texte).clamp(170.0 * k, 330.0 * k), h * k))
    }

    /// Fond de la languette, accroché sous `bas` et centré en `cx`, puis son contenu.
    fn draw_langue(&mut self, lk: &Look, cx: f32, bas: f32) {
        let k = self.k;
        let (w, h) = (self.langue_w.x, self.langue_h.x);
        if h < 1.0 {
            return;
        }
        let x = cx - w / 2.0;
        self.canvas.fill_bas_arrondi(x, bas, w, h, 15.0 * k, lk.bg, lk.alpha);
        if crate::verre::floute(lk.effet) {
            self.formes.push((x, bas - 16.0 * k, w, h + 16.0 * k, 15.0 * k));
        } else {
            self.ears(x, bas, w, (7.0 * k).min(h), lk.bg, lk.alpha);
        }
        let pleine = if self.langue == Languette::Volume { 34.0 } else { 36.0 } * k;
        let op = ((h / pleine - 0.55) / 0.45).clamp(0.0, 1.0);
        if op <= 0.0 {
            return;
        }
        let cy = bas + h / 2.0;
        match self.langue {
            Languette::Volume => {
                let (v, mute) = self.vol;
                let v = if mute { 0.0 } else { v };
                self.glyph(if mute { IC_MUTE } else { IC_VOL }, x + 22.0 * k, cy, 14.0 * k, lk.fg, op);
                let (tx, tw) = (x + 38.0 * k, w - 90.0 * k);
                self.slider_bar(lk, tx, cy, tw, v, op);
                let t = format!("{:.0} %", v * 100.0);
                let lw = self.bold.measure(&t, 11.5 * k);
                self.label(true, x + w - 14.0 * k - lw, cy - 11.5 * k * 0.68, &t, 11.5 * k, lk.fg, op);
                self.buttons.push(((x + 10.0 * k, bas, 26.0 * k, h), Act::Mute));
                self.vol_track = Some((tx, bas, tw, h));
            }
            Languette::Annonce => {
                let Some((_, n)) = self.annonce.clone() else { return };
                let r = (x + 4.0 * k, bas, w - 8.0 * k, h - 4.0 * k);
                // Un clic fait la même chose que sur la notification de Windows.
                let act = Act::NotifOuvrir(n.id);
                if self.hover_act == Some(act) {
                    self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.fg, 0.09 * op);
                }
                self.icone_notif(&n, x + 14.0 * k, cy - 12.0 * k, 24.0 * k, op, lk);
                let (tx, tw) = (x + 48.0 * k, w - 62.0 * k);
                let titre = fit(&mut self.bold, &n.titre, 12.5 * k, tw);
                if n.texte.is_empty() {
                    self.label(true, tx, cy - 12.5 * k * 0.68, &titre, 12.5 * k, lk.fg, op);
                } else {
                    let texte = fit(&mut self.text, &n.texte.replace(['\r', '\n'], " "), 11.5 * k, tw);
                    self.label(true, tx, cy - 16.5 * k, &titre, 12.5 * k, lk.fg, op);
                    self.label(false, tx, cy - 0.5 * k, &texte, 11.5 * k, lk.fg, 0.8 * op);
                }
                self.buttons.push((r, act));
            }
            Languette::Temoin => {
                let l = lignes_temoin();
                for (i, t) in l.iter().enumerate() {
                    let t = fit(&mut self.text, t, 12.0 * k, w - 28.0 * k);
                    let lw = self.text.measure(&t, 12.0 * k);
                    let y = cy + (i as f32 - l.len() as f32 / 2.0) * 18.0 * k;
                    self.label(false, x + (w - lw) / 2.0, y - 1.0 * k, &t, 12.0 * k, lk.fg, op);
                }
            }
            Languette::Proposee => {
                let Some((_, id)) = self.proposee.clone() else { return };
                let r = (x + 4.0 * k, bas, w - 8.0 * k, h - 4.0 * k);
                if self.hover_act == Some(Act::Proposee) {
                    self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.fg, 0.09 * op);
                }
                self.app_icon(&id, x + 14.0 * k, cy - 12.0 * k, 24.0 * k, op, lk);
                let (tx, tw) = (x + 48.0 * k, w - 62.0 * k);
                let nom = self.app_name(&id);
                let nom = fit(&mut self.bold, &nom, 12.5 * k, tw);
                self.label(true, tx, cy - 16.5 * k, &nom, 12.5 * k, lk.fg, op);
                self.label(false, tx, cy - 0.5 * k, texte_proposee(), 11.5 * k, lk.fg, 0.8 * op);
                self.buttons.push((r, Act::Proposee));
            }
            Languette::Image => {
                let Some(c) = self.image_copiee.and_then(|a| copies::une(a.1)) else { return };
                let r = (x + 4.0 * k, bas, w - 8.0 * k, h - 4.0 * k);
                let act = Act::ImageCopiee(c.id);
                if self.hover_act == Some(act) {
                    self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.fg, 0.09 * op);
                }
                self.tuile_copie(&c, x + 14.0 * k, cy - 22.0 * k, 42.0 * k, op, lk);
                let tx = x + 68.0 * k;
                self.label(true, tx, cy - 16.5 * k, &c.titre, 12.5 * k, lk.fg, op);
                self.label(false, tx, cy - 0.5 * k, texte_image(), 11.5 * k, lk.fg, 0.8 * op);
                self.buttons.push((r, act));
            }
        }
    }

    /// L'appli qu'on déplace passe devant une autre, ou de l'autre côté de l'heure : la
    /// liste des réglages est réordonnée tout de suite.
    fn deplacer(&mut self, x: f32, y: f32) {
        let Some(d) = &mut self.deplace else { return };
        (d.x, d.y) = (x, y);
        let d = d.clone();
        let place = |act: Act| self.buttons.iter().find(|b| b.1 == act).map(|b| b.0 .0 + b.0 .2 / 2.0);
        if d.pilule {
            let Some(heure) = place(Act::Ouvrir(P_HEURE)) else { return };
            // Rang parmi les autres applis du même côté de l'heure.
            let a_gauche = x < heure;
            let avant = |i: &usize| self.pill_apps[*i] != d.id && place(Act::PillApp(*i)).is_some_and(|c| c < x && (c < heure) == a_gauche);
            let rang = (0..self.pill_apps.len()).filter(avant).count();
            let c = config::get();
            let (g, dr) = (&c.ilot_pilule_gauche, &c.ilot_pilule_droite);
            if if a_gauche { g } else { dr }.iter().position(|a| *a == d.id) == Some(rang) {
                return;
            }
            config::update(|c| {
                c.ilot_pilule_gauche.retain(|a| *a != d.id);
                c.ilot_pilule_droite.retain(|a| *a != d.id);
                let l = if a_gauche { &mut c.ilot_pilule_gauche } else { &mut c.ilot_pilule_droite };
                l.insert(rang.min(l.len()), d.id.clone());
            });
        } else if let Some(Act::App(j)) = self.button_at(x, y) {
            config::update(|c| {
                if let Some(i) = c.ilot_apps.iter().position(|a| *a == d.id).filter(|&i| i != j && j < c.ilot_apps.len()) {
                    let a = c.ilot_apps.remove(i);
                    c.ilot_apps.insert(j, a);
                }
            });
        }
        self.draw(); // les places viennent de changer
    }

    /// L'icône déplacée suit la souris, par-dessus le reste.
    fn draw_deplace(&mut self, lk: &Look) {
        if let Some(d) = self.deplace.clone() {
            let t = if d.pilule { 22.0 } else { 34.0 } * self.k;
            let y = if d.pilule { d.y.clamp(t * 0.6, self.collapsed_h()) } else { d.y };
            self.app_icon(&d.id, d.x - t / 2.0, y - t / 2.0, t, 0.95, lk);
        }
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
            // La languette s'accroche au bord droit du bas : il lui faut la place.
            let langue = match self.langue_voulue() {
                Some((_, w, _)) => w + 54.0 * k,
                None if self.langue_h.x > 1.0 => self.langue_w.x + 54.0 * k,
                None => 0.0,
            };
            (self.collapsed_w().max(langue) + 8.0 * k * hv, self.collapsed_h() + 2.0 * k * hv)
        }
    }

    fn start_anim(&mut self) {
        if !self.timer_on {
            unsafe { SetTimer(self.hwnd, ANIM_TIMER, 15, None) };
            self.timer_on = true;
        }
    }

    /// Sort de la fine ligne (ou du haut de l'écran) pour montrer quelque chose.
    fn signaler(&mut self, ms: u64) {
        self.line = false;
        if !self.hover {
            self.left_at = Some(Instant::now() + Duration::from_millis(ms));
        }
        self.start_anim();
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
        // Pendant un menu ou un déplacement, rien ne se replie ni ne se range.
        let occupe = self.menu || self.deplace.is_some();
        // Replier le panneau peu après que la souris le quitte.
        if let Some(t) = self.left_at.filter(|_| !occupe) {
            let ms = Instant::now().saturating_duration_since(t).as_millis();
            let busy = self.drag_vol || self.drag_bright || self.saisie;
            if self.expanded && !busy && ms > 650 {
                self.expanded = false;
            }
            if cfg.ilot_ligne && !self.expanded && !self.hover && ms > 1300 {
                self.line = true;
            }
        }
        if !cfg.ilot_ligne {
            self.line = false;
        }
        let ht = if self.hover && !self.line { 1.0 } else { 0.0 };
        self.hover_t += (ht - self.hover_t) * 0.25;
        let hover_moving = (ht - self.hover_t).abs() > 0.01;
        let (tw, th) = self.target();
        let mut moving = self.w.step(tw);
        moving |= self.h.step(th);
        moving |= self.open.step(if self.expanded { 100.0 } else { 0.0 });
        let langue = self.langue_voulue();
        if let Some((quoi, w, _)) = langue {
            self.langue = quoi;
            if self.langue_h.x < 1.0 {
                self.langue_w = Spring { x: w, v: 0.0 };
            }
            moving |= self.langue_w.step(w);
        }
        moving |= self.langue_h.step(langue.map(|l| l.2).unwrap_or(0.0));
        self.langue_h.x = self.langue_h.x.max(0.0);
        let flash = self.vol_flash.is_some_and(|t| t.elapsed().as_millis() < 1600) || self.clip_flash.is_some_and(|t| t.elapsed().as_millis() < 1600);
        let annonce = self.annonce.as_ref().is_some_and(|a| a.0.elapsed().as_millis() < ANNONCE_MS + 100)
            || self.proposee.as_ref().is_some_and(|p| p.0.elapsed().as_millis() < PROPOSEE_MS + 100)
            || self.image_copiee.is_some_and(|p| p.0.elapsed().as_millis() < IMAGE_MS + 100);
        let depuis = self.left_at.map(|t| Instant::now().saturating_duration_since(t).as_millis());
        let waiting = depuis.is_some_and(|ms| ms < 1400) && (self.expanded || cfg.ilot_ligne || cfg.ilot_auto);
        // Rangé en haut de l'écran, sauf s'il a quelque chose à montrer.
        let ranger = cfg.ilot_auto && (!cfg.ilot_auto_max || self.maximisee) && !self.expanded && !occupe && !flash && !annonce && depuis.is_some_and(|ms| ms > 700);
        let but = if ranger { 1.0 } else { 0.0 };
        self.rentre += (but - self.rentre) * 0.22;
        if (but - self.rentre).abs() < 0.01 {
            self.rentre = but;
        } else {
            moving = true;
        }
        if (self.bureaux_but - self.bureaux_x).abs() > 0.004 {
            self.bureaux_x += (self.bureaux_but - self.bureaux_x) * 0.25;
            moving |= self.expanded && self.page == P_BUREAUX;
        }
        // Le chronomètre affiche les dixièmes quand son onglet est ouvert.
        let live_chrono = self.expanded && self.page == P_MINUTEUR && self.timer.as_ref().is_some_and(|t| t.mode == Mode::Chrono && t.running);
        let calme = !moving && !hover_moving && !flash && !annonce && !waiting && !live_chrono;
        // Les cercles des performances glissent : une image sur trois suffit.
        let cercles = calme && self.montre_perf() && crate::perf::en_route();
        self.perf_saut = if cercles { (self.perf_saut + 1) % 3 } else { 0 };
        if self.perf_saut > 0 {
            return;
        }
        self.draw();
        if calme && !cercles {
            unsafe {
                let _ = KillTimer(self.hwnd, ANIM_TIMER);
            }
            self.timer_on = false;
        }
    }

    /// Les performances se voient-elles dans l'îlot replié ?
    fn montre_perf(&self) -> bool {
        config::get().ilot_perf && !self.hidden && !self.line && self.rentre < 0.5 && (!self.expanded || self.style() == IlotStyle::Barre)
    }

    /// Appelé chaque seconde : heure, minuteur, plein écran.
    fn slow_tick(&mut self) {
        let cfg = config::get();
        let fg = foreground_app();
        if let Some(a) = &fg {
            self.last_app = a.clone();
        }
        let quiet = fg.as_ref().is_some_and(|a| cfg.ilot_discret.contains(a));
        self.demande &= self.expanded;
        let hide = !self.demande && (quiet || (cfg.ilot_plein_ecran && fullscreen_app(&self.mon)));
        if hide != self.hidden {
            self.hidden = hide;
            unsafe {
                let _ = ShowWindow(self.hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
        if !hide && !extras::menu_ouvert() {
            // Reste au-dessus (une autre fenêtre « toujours visible » a pu passer devant).
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        let maximisee = cfg.ilot_auto && cfg.ilot_auto_max && ecrans::par_cle(&self.ecran).is_some_and(|e| crate::dock::fenetre_maximisee(e.hmon));
        if maximisee != self.maximisee {
            self.maximisee = maximisee;
            self.start_anim();
        }
        self.verifier_place();
        // Une fenêtre a pu s'ouvrir sous la barre, ou y être glissée.
        if self.reserve.is_some() && !hide {
            unsafe {
                let devant = GetForegroundWindow();
                let mut pid = 0u32;
                GetWindowThreadProcessId(devant, Some(&mut pid));
                if !devant.is_invalid() && pid != std::process::id() && GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0 {
                    self.degager(devant);
                }
            }
        }
        // Windows n'annonce pas toujours le départ de la souris (clic, menu, fenêtre qui
        // passe devant) : on vérifie, sinon l'îlot resterait ouvert ou ne se rangerait plus.
        if self.hover && !self.drag_vol && !self.drag_bright && !self.menu && self.deplace.is_none() {
            let mut p = POINT::default();
            let dessus = unsafe { GetCursorPos(&mut p).is_ok() && WindowFromPoint(p) == self.hwnd };
            if !dessus {
                self.hover = false;
                self.hover_act = None;
                self.left_at.get_or_insert_with(Instant::now);
                self.start_anim();
            }
        }
        if !self.chef && self.timer.is_some() {
            self.start_anim();
        }
        if let Some(t) = self.timer.as_mut().filter(|_| self.chef) {
            match t.update(cfg.pomodoro_travail, cfg.pomodoro_pause) {
                Some(TimerEvent::Finished) => {
                    self.timer_done = Some(Instant::now());
                    self.page = P_MINUTEUR;
                    if cfg.ilot_son {
                        extras::chime();
                    }
                    self.hold_open(6);
                }
                Some(TimerEvent::PhaseChanged) => {
                    if cfg.ilot_son {
                        extras::chime();
                    }
                    self.page = P_MINUTEUR;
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
        if self.chef && cfg.ilot_maj {
            logiciels::veiller();
        }
        if self.expanded && self.page == P_BUREAUX && self.lire_bureaux() {
            self.start_anim();
        }
        // Une ligne de l'accueil a pu arriver ou partir : il change de hauteur.
        if self.expanded && self.page == P_ACCUEIL && (self.target().1 - self.h.x).abs() > 1.0 {
            self.start_anim();
        }
        if self.montre_perf() {
            let vu = self.tuiles_perf().iter().map(|t| t.texte(" ")).collect::<Vec<_>>().join("|");
            if vu != self.perf_vu {
                self.perf_vu = vu;
                self.start_anim();
            }
        }
        let c = clock_text(cfg.ilot_secondes);
        if c != self.clock {
            self.clock = c;
            self.start_anim();
        }
    }

    // --- actions ------------------------------------------------------------

    /// Relit ce que montre l'onglet ouvert.
    fn preparer(&mut self) {
        self.vol = media::volume().unwrap_or(self.vol);
        self.mois = 0;
        self.notif_defil = 0;
        self.maj_defil = 0;
        self.applis_defil = 0;
        self.cherche.clear();
        (self.filtre, self.presse_choix, self.presse_defil) = (Filtre::Tout, 0, 0);
        if self.page == P_BUREAUX {
            // Le bureau où l'on est, bien en vue.
            self.bureaux_but = bureaux::etat().actuel as f32 - 1.0;
            self.bureaux_x = self.bureaux_but.max(0.0);
            self.fen_icones.clear();
            self.lire_bureaux();
            crate::bureaux_vue::preparer_direct(self.hwnd);
        }
        self.maj_masquees = false;
        match self.page {
            P_CONTROLES => extras::controls_refresh(self.hwnd, WM_ISLAND_CTRL),
            P_MAJ => logiciels::chercher(false),
            P_HEURE | P_ACCUEIL => crate::agenda::refresh(false, self.hwnd, WM_ISLAND_MEDIA),
            _ => {}
        }
    }

    fn perform(&mut self, a: Act) {
        let cfg = config::get();
        match a {
            Act::Tab(p) => {
                self.page = p;
                self.preparer();
            }
            Act::Ouvrir(p) => {
                self.line = false;
                if self.expanded && self.page == p {
                    self.expanded = false;
                } else {
                    self.page = p;
                    self.expanded = true;
                    self.annonce = None;
                    self.preparer();
                }
            }
            Act::Taches => launch_app("sys:taskmgr"),
            Act::Temoin => extras::open_uri(if crate::temoin::usage().camera.is_empty() { w!("ms-settings:privacy-microphone") } else { w!("ms-settings:privacy-webcam") }),
            Act::MajUne(c) => logiciels::installer(Some(c)),
            Act::MajTout => logiciels::installer(None),
            Act::MajChercher => logiciels::chercher(true),
            Act::MajPasser => logiciels::passer(),
            Act::MajMasquer(c) => logiciels::masquer(c),
            Act::MajRemettre(c) => {
                logiciels::remettre(c);
                self.maj_masquees = !cfg.maj_masquees.is_empty() && !config::get().maj_masquees.is_empty();
            }
            Act::MajVueMasquees => (self.maj_masquees, self.maj_defil) = (!self.maj_masquees, 0),
            Act::EpinglerMaj => {
                config::update(|c| c.ilot_maj = !c.ilot_maj);
                media::prevenir(); // les îlots des autres écrans suivent
                reglages::refresh();
            }
            Act::MajWindows => {
                self.expanded = false;
                extras::open_uri(w!("ms-settings:windowsupdate"));
            }
            Act::Bureau(n) => {
                self.expanded = false;
                bureaux::aller(n);
            }
            Act::BureauFermer(n) => bureaux::fermer(n),
            Act::BureauNouveau => {
                self.expanded = false;
                bureaux::creer();
            }
            Act::Mois(m) => self.mois = if m == 0 { 0 } else { self.mois + m },
            Act::EpinglerMedia => {
                config::update(|c| c.ilot_media = !c.ilot_media);
                media::prevenir(); // les îlots des autres écrans suivent
                reglages::refresh();
            }
            Act::NotifOuvrir(id) => {
                notifs::ouvrir(id);
                self.expanded = false;
                self.annonce = None;
            }
            Act::NotifRetirer(id) => notifs::retirer(id),
            Act::NotifsVider => notifs::tout_retirer(),
            Act::NotifsAcces => extras::open_uri(w!("ms-settings:privacy-notifications")),
            Act::Ville => unsafe {
                self.expanded = false;
                let _ = PostMessageW(self.hwnd, WM_ISLAND_VILLE, WPARAM(0), LPARAM(0));
            },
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
            Act::CopieEpingler(id) => copies::epingler(id),
            Act::CopieRetirer(id) => copies::retirer(id),
            Act::CopiesVider => copies::vider(),
            Act::CopieFiltre(f) => (self.filtre, self.presse_choix, self.presse_defil) = (f, 0, 0),
            Act::Wifi => extras::toggle_radio(true, self.hwnd, WM_ISLAND_CTRL),
            Act::Bt => extras::toggle_radio(false, self.hwnd, WM_ISLAND_CTRL),
            Act::Dark => extras::toggle_dark_mode(),
            Act::Shot => {
                self.expanded = false;
                extras::open_uri(w!("ms-screenclip:"));
            }
            Act::Lock => extras::lock_pc(),
            Act::Settings => {
                self.expanded = false;
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_ISLAND_REGLAGES, WPARAM(0), LPARAM(0));
                }
            }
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
            Act::AppAdd | Act::ShelfItem(_) | Act::Notif(_) | Act::Proposee | Act::Copie(_) | Act::ImageCopiee(_) | Act::CopieChercher => {}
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
        self.elargir();
        let (cw, ch) = (self.canvas.w as f32, self.canvas.h as f32);
        self.canvas.px.fill(0);
        self.formes.clear();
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
                self.fond(&lk, (0.0, 0.0, cw, bar_h.round()), 0.0, lk.alpha);
                self.draw_bar_items(&lk, bar_h);
                self.draw_langue(&lk, cw / 2.0, bar_h.round());
                self.draw_deplace(&lk);
                if self.h.x > 2.0 {
                    let (pw, ph) = (self.w.x, self.h.x);
                    let px = (cw - pw) / 2.0;
                    let py = bar_h + 6.0 * k;
                    self.fond(&lk, (px, py, pw, ph.min(ch - py)), 22.0 * k, lk.au_moins(0.85));
                    if e > 0.05 {
                        self.draw_panel(&lk, (px, py, pw, ph), e);
                    }
                }
            }
            self.present();
            return;
        }

        let (w, mut h) = (self.w.x.max(1.0), self.h.x.max(1.0));
        let x = match cfg.ilot_position {
            IlotPosition::Gauche => 0.0,
            IlotPosition::Centre => (cw - w) / 2.0,
            IlotPosition::Droite => cw - w,
        };
        let notch = style == IlotStyle::Encoche;
        let y = if notch { 0.0 } else if self.line { 3.0 * k } else { 6.0 * k };

        let langue = self.langue_h.x >= 1.0;
        if langue {
            h = (y + h).round() - y; // bord net, pour que la languette s'y colle sans joint
        }
        if self.line {
            // Bande presque invisible autour de la ligne, pour l'attraper à la souris.
            self.hit_band(x - 30.0 * k, 0.0, w + 60.0 * k, 18.0 * k);
        }
        let r = if self.line { h / 2.0 } else { (h / 2.0).min(16.0 * k + 10.0 * k * e) };
        if notch {
            // Encoche : collée en haut, coins du bas arrondis, et deux petits
            // congés qui la raccordent au bord de l'écran.
            self.fond(&lk, (x, -r, w, h + r), r, lk.alpha);
            // (Le verre n'a pas de congés : la teinte seule y ferait deux taches.)
            if !self.line && !crate::verre::floute(lk.effet) {
                self.ears(x, 0.0, w, 8.0 * k, lk.bg, lk.alpha);
            }
        } else {
            self.fond(&lk, (x, y, w, h), r, lk.alpha);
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
        if langue {
            self.draw_langue(&lk, x + w / 2.0, y + h);
        }
        self.draw_deplace(&lk);
        self.present();
    }

    /// Bande de pixels quasi transparents (alpha 1/255) : invisible, mais elle
    /// reçoit la souris.
    fn hit_band(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.canvas.fill_round_rect(x, y, w, h, 0.0, [0, 0, 0], 1.5 / 255.0);
    }

    /// Un fond de l'îlot : sa couleur, et l'effet choisi.
    fn fond(&mut self, lk: &Look, (x, y, w, h): R4, r: f32, alpha: f32) {
        self.canvas.fill_round_rect(x, y, w, h, r, lk.bg, alpha);
        match lk.effet {
            Effet::VerreTransparent => self.canvas.reflet_forme(x, y, w, h, r, lk.reste),
            Effet::Teinte => {}
            _ => self.formes.push((x, y, w, h, r)),
        }
    }

    /// Petits congés qui raccordent les côtés d'une forme au bord `y`, au-dessus d'elle.
    fn ears(&mut self, x: f32, y: f32, w: f32, e: f32, rgb: [u8; 3], a: f32) {
        let haut = y.round() as i32;
        for (cx, from, to) in [(x - e, x - e, x), (x + w + e, x + w, x + w + e)] {
            for yy in 0..(e.ceil() as i32) {
                for xx in (from.floor() as i32)..(to.ceil() as i32) {
                    let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let d = ((px - cx).powi(2) + (py - e).powi(2)).sqrt();
                    let cov = (d - e + 0.5).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.canvas.blend(xx, haut + yy, rgb, a * cov);
                    }
                }
            }
        }
    }

    /// Icône centrée en (cx, cy), avec son trait à la couleur d'accent si elle est de la couleur
    /// du texte (une icône déjà colorée reste d'une seule couleur).
    fn glyph(&mut self, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], op: f32) {
        let lk = look();
        let ton = if rgb == lk.fg { crate::traits::ton(lk.accent, lk.fg) } else { rgb };
        self.glyph_ton(ch, cx, cy, px, rgb, ton, op);
    }

    #[allow(clippy::too_many_arguments)]
    fn glyph_ton(&mut self, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], ton: [u8; 3], op: f32) {
        if crate::traits::dessiner(&mut self.canvas, ch, cx, cy, px, rgb, ton, op) {
            return;
        }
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
        self.glyph_ton(ch, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, px, lk.fg, crate::traits::ton(lk.accent, lk.fg), op);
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
        let right: Vec<(u8, f32)> = items.iter().copied().filter(|i| matches!(i.0, 3 | 5 | 6 | 9 | 12 | 13 | 14)).collect();
        let mut rx = cw - 16.0 * k - right.iter().map(|i| i.1 + 14.0 * k).sum::<f32>() + 14.0 * k;
        self.draw_row(lk, &right, &mut rx, cy, 14.0 * k, 1.0);
        for it in items.iter().filter(|i| matches!(i.0, 1 | 7)) {
            let mut x = 16.0 * k;
            self.draw_row(lk, &[*it], &mut x, cy, 0.0, 1.0);
        }
        // Au centre : l'heure, la cloche, la météo et les applis épinglées de chaque côté.
        if let Some(h) = items.iter().position(|i| i.0 == 2) {
            let gap = 14.0 * k;
            let autour = |v: &[(u8, f32)]| v.iter().copied().filter(|i| matches!(i.0, 8 | 10) || i.0 >= 100).collect::<Vec<_>>();
            let mut centre = autour(&items[..h]);
            let mut x = (cw - items[h].1) / 2.0 - centre.iter().map(|i| i.1 + gap).sum::<f32>();
            centre.push(items[h]);
            centre.extend(autour(&items[h + 1..]));
            self.draw_row(lk, &centre, &mut x, cy, gap, 1.0);
        }
    }

    fn draw_row(&mut self, lk: &Look, items: &[(u8, f32)], x: &mut f32, cy: f32, gap: f32, op: f32) {
        let k = self.k;
        let cfg = config::get();
        let barre = cfg.ilot_style == IlotStyle::Barre;
        for &(kind, w) in items {
            // Chaque élément ouvre l'onglet qui le détaille (quand l'îlot est replié, ou en barre).
            let onglet = match kind {
                1 => Some(P_LECTURE),
                2 => Some(P_HEURE),
                5 => Some(P_MINUTEUR),
                6 => Some(P_ETAGERE),
                8 => Some(P_METEO),
                10 => Some(P_NOTIFS),
                12 => Some(P_MAJ),
                13 => Some(P_BUREAUX),
                _ => None,
            };
            if let Some(p) = onglet.filter(|_| barre || self.open.x < 10.0) {
                let r = (*x - 6.0 * k, cy - 13.0 * k, w + 12.0 * k, 26.0 * k);
                if self.hover_act == Some(Act::Ouvrir(p)) {
                    self.canvas.fill_round_rect(r.0, r.1 + 1.0 * k, r.2, r.3 - 2.0 * k, 12.0 * k, lk.fg, 0.10 * op);
                }
                self.buttons.push((r, Act::Ouvrir(p)));
            }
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
                    crate::perf::avancer(&p);
                    let t = self.tuiles_perf();
                    if barre || self.open.x < 10.0 {
                        let r = (*x - 6.0 * k, cy - 13.0 * k, w + 12.0 * k, 26.0 * k);
                        if self.hover_act == Some(Act::Taches) {
                            self.canvas.fill_round_rect(r.0, r.1 + 1.0 * k, r.2, r.3 - 2.0 * k, 12.0 * k, lk.fg, 0.10 * op);
                        }
                        self.buttons.push((r, Act::Taches));
                    }
                    crate::perf::ligne(&mut self.canvas, &mut self.text, &t, *x, cy, k, lk.fg, op);
                }
                10 => {
                    let (n, neuves) = notifs::compte();
                    self.glyph(IC_NOTIF, *x + 8.0 * k, cy, 13.5 * k, lk.fg, op * if n > 0 { 1.0 } else { 0.55 });
                    if neuves {
                        self.canvas.fill_round_rect(*x + 10.0 * k, cy - 8.0 * k, 6.5 * k, 6.5 * k, 3.25 * k, [255, 69, 58], op);
                    }
                    if n > 0 {
                        self.label(false, *x + 20.0 * k, cy - 12.0 * k * 0.68, &nombre(n), 12.0 * k, lk.fg, 0.85 * op);
                    }
                }
                12 => {
                    let n = logiciels::etat().compte();
                    self.glyph(IC_MAJ, *x + 8.0 * k, cy, 13.0 * k, lk.fg, op * if n > 0 { 1.0 } else { 0.45 });
                    if n > 0 {
                        self.canvas.fill_round_rect(*x + 11.5 * k, cy - 8.5 * k, 6.5 * k, 6.5 * k, 3.25 * k, [255, 159, 10], op);
                        self.label(false, *x + 20.0 * k, cy - 12.0 * k * 0.68, &nombre(n), 12.0 * k, lk.fg, 0.85 * op);
                    }
                }
                14 => {
                    let u = crate::temoin::usage();
                    if barre || self.open.x < 10.0 {
                        let r = (*x - 6.0 * k, cy - 13.0 * k, w + 12.0 * k, 26.0 * k);
                        if self.hover_act == Some(Act::Temoin) {
                            self.canvas.fill_round_rect(r.0, r.1 + 1.0 * k, r.2, r.3 - 2.0 * k, 12.0 * k, lk.fg, 0.10 * op);
                        }
                        self.buttons.push((r, Act::Temoin));
                    }
                    let mut gx = *x + 8.0 * k;
                    for (oui, ic, rgb) in [(!u.camera.is_empty(), IC_CAMERA, [48, 200, 90]), (!u.micro.is_empty(), IC_MICRO, [255, 159, 10])] {
                        if oui {
                            self.glyph(ic, gx, cy, 14.0 * k, rgb, op);
                            gx += 18.0 * k;
                        }
                    }
                }
                13 => bureaux::icone(&mut self.canvas, &mut self.bold, *x, cy, k, bureaux::etat().actuel + 1, lk.fg, op),
                n if n >= 100 => {
                    let i = (n - 100) as usize;
                    if let Some(id) = self.pill_apps.get(i).cloned() {
                        let sz = 18.0 * k;
                        let r = (*x + 1.0 * k, cy - sz / 2.0, sz, sz);
                        if self.hover_act == Some(Act::PillApp(i)) {
                            self.canvas.fill_round_rect(r.0 - 3.0 * k, r.1 - 3.0 * k, sz + 6.0 * k, sz + 6.0 * k, 6.0 * k, lk.fg, 0.18 * op);
                        }
                        let pris = self.deplace.as_ref().is_some_and(|d| d.pilule && d.id == id);
                        self.app_icon(&id, r.0, r.1, sz, op * if pris { 0.3 } else { 1.0 }, lk);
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
            self.page = P_HEURE;
        }
        // Les onglets se serrent quand ils sont nombreux.
        let n = pages.len() as f32;
        let gap = if n > 9.0 { 3.0 } else { 6.0 } * k;
        let tw = ((sw - 20.0 * k - gap * (n - 1.0)) / n).min(40.0 * k);
        let total = tw * n + gap * (n - 1.0);
        let mut tx = sx + (sw - total) / 2.0;
        let ty = sy + 10.0 * k;
        for (p, ic) in pages {
            let r = (tx, ty, tw, 28.0 * k);
            let sel = self.page == p;
            let hot = self.hover_act == Some(Act::Tab(p));
            if sel || hot {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 14.0 * k, lk.fg, (if sel { 0.18 } else { 0.10 }) * op);
            }
            // Seul l'onglet ouvert (ou survolé) prend la couleur.
            let ton = if sel || hot { crate::traits::ton(lk.accent, lk.fg) } else { lk.fg };
            self.glyph_ton(ic, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 14.0 * k, lk.fg, ton, op * if sel { 1.0 } else { 0.6 });
            if p == P_MAJ && logiciels::etat().compte() > 0 {
                self.canvas.fill_round_rect(r.0 + r.2 / 2.0 + 4.5 * k, r.1 + 5.0 * k, 6.0 * k, 6.0 * k, 3.0 * k, [255, 159, 10], op);
            }
            if e > 0.9 {
                self.buttons.push((r, Act::Tab(p)));
            }
            tx += tw + gap;
        }
        let content = (sx + 18.0 * k, sy + 50.0 * k, sw - 36.0 * k, sh - 50.0 * k - 16.0 * k);
        match self.page {
            P_LECTURE => self.page_lecture(lk, content, op, e),
            P_MINUTEUR => self.page_timer(lk, content, op, e),
            P_ETAGERE => self.page_shelf(lk, content, op, e),
            P_PRESSE => self.page_clip(lk, content, op, e),
            P_CONTROLES => self.page_controls(lk, content, op, e),
            P_APPLIS => self.page_apps(lk, content, op, e),
            P_METEO => self.page_weather(lk, content, op, e),
            P_MAJ => self.page_maj(lk, content, op, e),
            P_NOTIFS => self.page_notifs(lk, content, op, e),
            P_CACHEES => self.page_cachees(lk, content, op, e),
            P_BUREAUX => self.page_bureaux(lk, content, op, e),
            P_ACCUEIL => self.page_accueil(lk, content, op, e),
            _ => self.page_heure(lk, content, op, e),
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

    /// Ce que l'accueil a à montrer sous l'heure, dans l'ordre. Rien de vide : une ligne absente
    /// laisse sa place.
    fn lignes_accueil(&self) -> Vec<Resume> {
        let cfg = config::get();
        let mut v = Vec::new();
        if self.timer.is_some() {
            v.push(Resume::Minuteur);
        }
        if self.media.present() {
            v.push(Resume::Lecture);
        }
        let (jour, _, _) = crate::agenda::today();
        if let Some(ev) = crate::agenda::events(jour, jour + 7).into_iter().next() {
            v.push(Resume::Rendezvous(ev.day - jour, ev.time.map(|t| (t.0 as u32, t.1 as u32)), ev.title.clone()));
        }
        if cfg.ilot_notifs {
            if let Some(n) = notifs::liste().into_iter().next() {
                v.push(Resume::Notification(n));
            }
        }
        if cfg.ilot_presse {
            // La plus récente, et non la première épinglée.
            if let Some(c) = copies::liste(Filtre::Tout, "").into_iter().max_by_key(|c| c.quand) {
                v.push(Resume::Copie(c));
            }
        }
        v
    }

    /// L'accueil : l'heure et la météo, puis une ligne par chose en cours. Un clic sur une
    /// ligne ouvre son onglet.
    fn page_accueil(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, _) = c;
        let meteo = if config::get().ilot_meteo { crate::sysinfo::meteo() } else { None };
        // En haut : l'heure et la date, puis la météo à droite.
        let mw = match &meteo {
            Some(m) => (self.text.measure(crate::sysinfo::describe(m.code), 11.5 * k) + 56.0 * k).clamp(96.0 * k, 160.0 * k),
            None => 0.0,
        };
        let survol = |s: &Self, p: u8| s.hover_act == Some(Act::Tab(p));
        let rh = (cx - 6.0 * k, cy - 4.0 * k, cw - mw + 6.0 * k, 54.0 * k);
        if survol(self, P_HEURE) {
            self.canvas.fill_round_rect(rh.0, rh.1, rh.2, rh.3, 12.0 * k, lk.fg, 0.08 * op);
        }
        let clock = self.clock.clone();
        let px = if clock.len() > 5 { 30.0 } else { 38.0 } * k;
        self.label(true, cx + 2.0 * k, cy + 23.0 * k - px * 0.68, &clock, px, lk.fg, op);
        let tx = cx + 14.0 * k + self.bold.measure(&clock, px);
        let date = long_date();
        let lignes = self.text.wrap2(&date, 13.0 * k, (cx + cw - mw - tx).max(40.0 * k));
        let y0 = cy + 23.0 * k - lignes.len() as f32 * 8.5 * k;
        for (i, l) in lignes.iter().enumerate() {
            self.label(false, tx, y0 + i as f32 * 17.0 * k, l, 13.0 * k, lk.fg, 0.7 * op);
        }
        if let Some(m) = &meteo {
            let r = (cx + cw - mw, rh.1, mw + 6.0 * k, rh.3);
            if survol(self, P_METEO) {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 12.0 * k, lk.fg, 0.08 * op);
            }
            weather_icon(&mut self.canvas, r.0 + 24.0 * k, cy + 23.0 * k, 32.0 * k, m.code, m.day, lk.fg, op);
            let (x, large) = (r.0 + 48.0 * k, mw - 50.0 * k);
            self.label(true, x, cy + 4.0 * k, &format!("{:.0}°", m.temp), 18.0 * k, lk.fg, op);
            let d = fit(&mut self.text, crate::sysinfo::describe(m.code), 11.5 * k, large);
            self.label(false, x, cy + 27.0 * k, &d, 11.5 * k, lk.fg, 0.65 * op);
            if e > 0.9 {
                self.buttons.push((r, Act::Tab(P_METEO)));
            }
        }
        if e > 0.9 {
            self.buttons.push((rh, Act::Tab(P_HEURE)));
        }

        for (i, ligne) in self.lignes_accueil().into_iter().enumerate() {
            let r = (cx, cy + (60.0 + i as f32 * 52.0) * k, cw, 46.0 * k);
            let page = match &ligne {
                Resume::Minuteur => P_MINUTEUR,
                Resume::Lecture => P_LECTURE,
                Resume::Rendezvous(..) => P_HEURE,
                Resume::Notification(_) => P_NOTIFS,
                Resume::Copie(_) => P_PRESSE,
            };
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 11.0 * k, lk.fg, if survol(self, page) { 0.14 } else { 0.07 } * op);
            if e > 0.9 {
                self.buttons.push((r, Act::Tab(page)));
            }
            let (ix, iy, s) = (r.0 + 7.0 * k, r.1 + 7.0 * k, 32.0 * k);
            let mut droite = 10.0 * k;
            let (titre, detail) = match &ligne {
                Resume::Minuteur => {
                    let t = self.timer.clone().unwrap();
                    let col = timer_color(&t);
                    let frac = if t.mode == Mode::Chrono { t.progress() } else { 1.0 - t.progress() };
                    self.ring(ix + s / 2.0, iy + s / 2.0, 13.0 * k, 3.0 * k, frac, col, lk.fg, op);
                    let quoi = match t.mode {
                        Mode::Pomodoro if t.focus => tr("Concentration", "Focus"),
                        Mode::Pomodoro => tr("Pause", "Break"),
                        Mode::Minuteur if self.timer_done.is_some() => tr("Terminé !", "Done!"),
                        Mode::Minuteur => tr("Minuteur", "Timer"),
                        Mode::Chrono => tr("Chronomètre", "Stopwatch"),
                    };
                    (t.text(false), quoi.to_string())
                }
                Resume::Lecture => {
                    self.art(ix, iy, s, 7.0 * k, op, lk);
                    let play = if self.media.playing { IC_PAUSE } else { IC_PLAY };
                    for (n, (act, ic)) in [(Act::Next, IC_NEXT), (Act::Play, play), (Act::Prev, IC_PREV)].into_iter().enumerate() {
                        let b = 30.0 * k;
                        self.icon_button(act, (r.0 + r.2 - 8.0 * k - b - n as f32 * (b + 6.0 * k), r.1 + 8.0 * k, b, b), ic, 12.0 * k, lk, op, e);
                    }
                    droite = 120.0 * k;
                    (self.media.title.clone(), self.media.artist.clone())
                }
                Resume::Rendezvous(dans, heure, titre) => {
                    self.canvas.fill_round_rect(ix, iy, s, s, 8.0 * k, reglages::accent(), op);
                    self.glyph_ton(IC_HEURE, ix + s / 2.0, iy + s / 2.0, 14.0 * k, [255; 3], [255; 3], op);
                    let mut quand = match dans {
                        0 => tr("Aujourd'hui", "Today").to_string(),
                        1 => tr("Demain", "Tomorrow").to_string(),
                        n if langue() == config::Langue::Fr => format!("Dans {n} jours"),
                        n => format!("In {n} days"),
                    };
                    if let Some((h, m)) = heure {
                        quand += &format!(" · {h:02}:{m:02}");
                    }
                    (titre.clone(), quand)
                }
                Resume::Notification(n) => {
                    self.icone_notif(n, ix + 2.0 * k, iy + 2.0 * k, 28.0 * k, op, lk);
                    let heure = n.heure();
                    let hw = self.text.measure(&heure, 11.0 * k);
                    self.label(false, r.0 + r.2 - 10.0 * k - hw, r.1 + 8.0 * k, &heure, 11.0 * k, lk.fg, 0.55 * op);
                    droite = hw + 18.0 * k;
                    let autres = notifs::compte().0.saturating_sub(1);
                    let d = [n.appli.as_str(), n.texte.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                    if autres > 0 {
                        // Combien d'autres attendent, sous l'heure.
                        let t = format!("+{}", nombre(autres));
                        let w = self.text.measure(&t, 11.0 * k);
                        self.label(false, r.0 + r.2 - 10.0 * k - w, r.1 + 24.0 * k, &t, 11.0 * k, lk.fg, 0.55 * op);
                    }
                    (n.titre.clone(), d)
                }
                Resume::Copie(c) => {
                    self.tuile_copie(c, ix, iy, s, op, lk);
                    // L'accueil s'ouvre à tout moment, devant n'importe qui : pas de mot de passe ici.
                    let secret = matches!(&c.contenu, Contenu::Texte(t) if c.lien().is_none() && ressemble_mot_de_passe(t));
                    let titre = if secret { "••••••••".to_string() } else { c.titre.to_string() };
                    (titre, format!("{} · {}", tr("Dernière copie", "Last copy"), c.detail()))
                }
            };
            let tx = ix + s + 10.0 * k;
            let large = r.0 + r.2 - droite - tx;
            let titre = fit(&mut self.bold, &titre, 12.5 * k, large);
            let detail = fit(&mut self.text, &detail, 11.5 * k, large);
            self.label(true, tx, r.1 + 6.0 * k, &titre, 12.5 * k, lk.fg, op);
            self.label(false, tx, r.1 + 24.0 * k, &detail, 11.5 * k, lk.fg, 0.62 * op);
        }
    }

    /// Grande heure, date et prochains événements à gauche ; calendrier à droite.
    fn page_heure(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let gauche = 168.0 * k;
        let taille = if self.clock.len() > 5 { 34.0 } else { 44.0 } * k;
        let clock = self.clock.clone();
        self.label(true, cx + 2.0 * k, cy + 4.0 * k, &clock, taille, lk.fg, op);
        let d = fit(&mut self.text, &long_date(), 13.0 * k, gauche);
        self.label(false, cx + 4.0 * k, cy + 62.0 * k, &d, 13.0 * k, lk.fg, 0.7 * op);
        self.canvas.fill_round_rect(cx + 4.0 * k, cy + 92.0 * k, gauche - 12.0 * k, 1.0, 0.0, lk.fg, 0.14 * op);
        let (jour, _, _) = crate::agenda::today();
        let evs: Vec<_> = crate::agenda::events(jour, jour + 45).into_iter().take(3).collect();
        let y0 = cy + 102.0 * k;
        if evs.is_empty() {
            let msg = if config::get().agenda_source.is_empty() {
                tr("Ajoute ton agenda dans Réglages → Widgets.", "Add your calendar in Settings → Widgets.")
            } else {
                tr("Rien de prévu.", "Nothing planned.")
            };
            for (i, l) in self.text.wrap2(msg, 12.0 * k, gauche - 12.0 * k).into_iter().enumerate() {
                self.label(false, cx + 4.0 * k, y0 + i as f32 * 17.0 * k, &l, 12.0 * k, lk.fg, 0.55 * op);
            }
        }
        for (i, ev) in evs.iter().enumerate() {
            let y = y0 + i as f32 * 40.0 * k;
            let (_, m, j) = crate::agenda::civil_from_days(ev.day);
            let mut quand = match ev.day - jour {
                0 => tr("Aujourd'hui", "Today").to_string(),
                1 => tr("Demain", "Tomorrow").to_string(),
                _ if langue() == config::Langue::Fr => format!("{j:02}/{m:02}"),
                _ => format!("{m:02}/{j:02}"),
            };
            if let Some((h, mn)) = ev.time {
                quand += &format!(" · {h:02}:{mn:02}");
            }
            self.canvas.fill_round_rect(cx + 4.0 * k, y + 2.0 * k, 3.0 * k, 30.0 * k, 1.5 * k, reglages::accent(), op);
            self.label(false, cx + 14.0 * k, y, &quand, 11.0 * k, lk.fg, 0.6 * op);
            let t = fit(&mut self.text, &ev.title, 12.5 * k, gauche - 22.0 * k);
            self.label(false, cx + 14.0 * k, y + 15.0 * k, &t, 12.5 * k, lk.fg, 0.95 * op);
        }
        // Le calendrier du widget, dessiné à part puis posé ici.
        let x = (cx + gauche) as i32;
        let mut t = Canvas::new((cx + cw + 8.0 * k) as i32 - x, (ch + 8.0 * k) as i32);
        let survol = match self.hover_act {
            Some(Act::Mois(m)) => Some(m),
            _ => None,
        };
        let zones = crate::widgets::dessiner_calendrier(&mut t, &mut self.text, &mut self.bold, &mut self.icons, k, lk.fg, false, self.mois, survol);
        for py in 0..t.h {
            for px in 0..t.w {
                self.canvas.blend_premul(x + px, cy as i32 + py, t.px[(py * t.w + px) as usize], op);
            }
        }
        if e > 0.9 {
            self.buttons.extend(zones.into_iter().map(|(r, m)| ((r.0 + x as f32, r.1 + cy, r.2, r.3), Act::Mois(m))));
        }
    }

    /// Le morceau en cours, ses commandes, et s'il s'affiche ou non dans l'îlot replié.
    fn page_lecture(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let s = 92.0 * k;
        self.art(cx, cy + 2.0 * k, s, 12.0 * k, op, lk);
        let col_x = cx + s + 16.0 * k;
        let col_w = (cx + cw - col_x).max(10.0 * k);
        let present = self.media.present();
        let (titre, artiste) = if present {
            (self.media.title.clone(), self.media.artist.clone())
        } else {
            (tr("Rien en lecture", "Nothing playing").to_string(), tr("Lance un morceau ou une vidéo.", "Play a song or a video.").to_string())
        };
        let titre = fit(&mut self.bold, &titre, 15.0 * k, col_w);
        self.label(true, col_x, cy + 2.0 * k, &titre, 15.0 * k, lk.fg, op);
        let artiste = fit(&mut self.text, &artiste, 12.5 * k, col_w);
        self.label(false, col_x, cy + 24.0 * k, &artiste, 12.5 * k, lk.fg, 0.62 * op);
        if present {
            let by = cy + 50.0 * k;
            let mid = col_x + col_w / 2.0;
            let play = if self.media.playing { IC_PAUSE } else { IC_PLAY };
            for (i, (act, ic)) in [(Act::Prev, IC_PREV), (Act::Play, play), (Act::Next, IC_NEXT)].into_iter().enumerate() {
                let size = if act == Act::Play { 40.0 } else { 34.0 } * k;
                let bx = mid + (i as f32 - 1.0) * 50.0 * k;
                let r = (bx - size / 2.0, by + (40.0 * k - size) / 2.0, size, size);
                self.icon_button(act, r, ic, if act == Act::Play { 16.0 } else { 13.0 } * k, lk, op, e);
            }
        }
        // Épinglage dans la pilule, l'encoche ou la barre.
        let epingle = config::get().ilot_media;
        let r = (cx, cy + 106.0 * k, cw, 30.0 * k);
        let hot = self.hover_act == Some(Act::EpinglerMedia);
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, lk.fg, if hot { 0.16 } else { 0.08 } * op);
        self.glyph(IC_EPINGLE, r.0 + 17.0 * k, r.1 + r.3 / 2.0, 13.0 * k, lk.fg, if epingle { 1.0 } else { 0.5 } * op);
        let lieu = match self.style() {
            IlotStyle::Pilule => tr("Afficher le morceau dans la pilule", "Show the track in the pill"),
            IlotStyle::Encoche => tr("Afficher le morceau dans l'encoche", "Show the track in the notch"),
            IlotStyle::Barre => tr("Afficher le morceau dans la barre", "Show the track in the bar"),
        };
        let asc = self.text.ascent(12.5 * k);
        self.label(false, r.0 + 34.0 * k, r.1 + r.3 / 2.0 - asc * 0.62, lieu, 12.5 * k, lk.fg, op);
        // Interrupteur
        let (iw, ih) = (32.0 * k, 17.0 * k);
        let (ix, iy) = (r.0 + r.2 - iw - 10.0 * k, r.1 + (r.3 - ih) / 2.0);
        let (fond, a) = if epingle { (reglages::accent(), 1.0) } else { (lk.fg, 0.25) };
        self.canvas.fill_round_rect(ix, iy, iw, ih, ih / 2.0, fond, a * op);
        let p = ih - 5.0 * k;
        let px = if epingle { ix + iw - p - 2.5 * k } else { ix + 2.5 * k };
        self.canvas.fill_round_rect(px, iy + 2.5 * k, p, p, p / 2.0, [255, 255, 255], op);
        if e > 0.9 {
            self.buttons.push((r, Act::EpinglerMedia));
        }
        self.volume_row(lk, cx, cy + ch - 10.0 * k, cw, op, e);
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

    /// Le carré à gauche d'une copie : l'image, l'icône du fichier, la couleur…
    fn tuile_copie(&mut self, c: &Copie, x: f32, y: f32, s: f32, op: f32, lk: &Look) {
        let r = 7.0 * self.k;
        let image = matches!(c.contenu, Contenu::Image(..));
        if let Some(v) = c.vignette.clone() {
            let clip = move |px: i32, py: i32| {
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let (cx, cy) = (fx.max(x + r).min(x + s - r), fy.max(y + r).min(y + s - r));
                !image || (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r
            };
            let m = if image { 0.0 } else { s * 0.12 };
            return self.canvas.draw_image(&v, (x + m) as i32, (y + m) as i32, (s - 2.0 * m) as i32, op, &clip);
        }
        if let Some(rgb) = c.couleur() {
            self.canvas.fill_round_rect(x, y, s, s, r, lk.fg, 0.35 * op);
            return self.canvas.fill_round_rect(x + 1.0, y + 1.0, s - 2.0, s - 2.0, r - 1.0, rgb, op);
        }
        self.canvas.fill_round_rect(x, y, s, s, r, lk.fg, 0.10 * op);
        let ch = match c.contenu {
            Contenu::Image(..) => IC_IMAGE,
            Contenu::Fichiers(_) => IC_FICHIER,
            _ if c.lien().is_some() => IC_LIEN,
            _ => IC_TEXTE,
        };
        self.glyph(ch, x + s / 2.0, y + s / 2.0, s * 0.45, lk.fg, 0.85 * op);
    }

    fn copies_visibles(&self) -> Vec<Copie> {
        copies::liste(self.filtre, &self.cherche)
    }

    fn page_clip(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let accent = reglages::accent();
        // La recherche, puis les genres.
        let genres = [(Filtre::Tout, IC_TOUT), (Filtre::Textes, IC_TEXTE), (Filtre::Images, IC_IMAGE), (Filtre::Fichiers, IC_FICHIER)];
        let gw = 34.0 * k;
        let champ = (cx, cy - 4.0 * k, cw - gw * genres.len() as f32 - 6.0 * k, 30.0 * k);
        if self.saisie {
            self.canvas.fill_round_rect(champ.0 - 1.5 * k, champ.1 - 1.5 * k, champ.2 + 3.0 * k, champ.3 + 3.0 * k, 10.5 * k, accent, 0.9 * op);
            self.canvas.fill_round_rect(champ.0, champ.1, champ.2, champ.3, 9.0 * k, lk.bg, op);
        }
        let dessus = self.hover_act == Some(Act::CopieChercher);
        self.canvas.fill_round_rect(champ.0, champ.1, champ.2, champ.3, 9.0 * k, lk.fg, if dessus { 0.14 } else { 0.09 } * op);
        let my = champ.1 + champ.3 / 2.0;
        self.glyph(IC_LOUPE, champ.0 + 16.0 * k, my, 12.0 * k, lk.fg, 0.7 * op);
        let (tx, ty) = (champ.0 + 30.0 * k, my - self.text.ascent(12.5 * k) * 0.62);
        if self.cherche.is_empty() {
            let t = fit(&mut self.text, tr("Chercher dans ce que tu as copié", "Search what you copied"), 12.5 * k, champ.2 - 40.0 * k);
            self.label(false, tx, ty, &t, 12.5 * k, lk.fg, 0.5 * op);
        } else {
            // La fin reste visible.
            let mut t = self.cherche.as_str();
            while self.text.measure(t, 12.5 * k) > champ.2 - 42.0 * k {
                t = &t[t.chars().next().map_or(0, char::len_utf8)..];
            }
            let t = t.to_string();
            self.label(false, tx, ty, &t, 12.5 * k, lk.fg, op);
            if self.saisie {
                let fin = tx + self.text.measure(&t, 12.5 * k) + 1.0 * k;
                self.canvas.fill_round_rect(fin, my - 8.0 * k, 1.5 * k, 16.0 * k, 0.7 * k, accent, op);
            }
        }
        if e > 0.9 {
            self.buttons.push((champ, Act::CopieChercher));
        }
        for (n, (f, ic)) in genres.into_iter().enumerate() {
            let r = (cx + cw - gw * (genres.len() - n) as f32 + 2.0 * k, champ.1, gw - 4.0 * k, champ.3);
            let act = Act::CopieFiltre(f);
            let (choisi, dessus) = (self.filtre == f, self.hover_act == Some(act));
            if choisi || dessus {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, lk.fg, if choisi { 0.18 } else { 0.10 } * op);
            }
            self.glyph(ic, r.0 + r.2 / 2.0, my, 13.0 * k, lk.fg, if choisi { 1.0 } else { 0.6 } * op);
            if e > 0.9 {
                self.buttons.push((r, act));
            }
        }

        let liste = self.copies_visibles();
        let (haut, bas) = (cy + 34.0 * k, cy + ch - 20.0 * k);
        if liste.is_empty() {
            let rien = self.cherche.is_empty() && self.filtre == Filtre::Tout;
            let l = if rien { tr("Rien de copié pour l'instant.", "Nothing copied yet.") } else { tr("Aucune copie ne correspond.", "Nothing matches.") };
            let w = self.text.measure(l, 13.0 * k);
            let m = (haut + bas) / 2.0;
            self.glyph(IC_CLIP, cx + cw / 2.0, m - 18.0 * k, 22.0 * k, lk.fg, 0.35 * op);
            return self.label(false, cx + (cw - w) / 2.0, m + 4.0 * k, l, 13.0 * k, lk.fg, 0.6 * op);
        }
        let pas = 45.0 * k;
        let visibles = (((bas - haut + 4.0 * k) / pas) as usize).max(1);
        let reste = liste.len().saturating_sub(visibles);
        self.presse_choix = self.presse_choix.min(liste.len() - 1);
        self.presse_defil = self.presse_defil.min(reste);
        for (n, c) in liste.iter().enumerate().skip(self.presse_defil).take(visibles) {
            let r = (cx, haut + (n - self.presse_defil) as f32 * pas, cw - if reste > 0 { 8.0 * k } else { 0.0 }, pas - 4.0 * k);
            let (prendre, epingler, retirer) = (Act::Copie(c.id), Act::CopieEpingler(c.id), Act::CopieRetirer(c.id));
            let dessus = [prendre, epingler, retirer].iter().any(|a| self.hover_act == Some(*a));
            let choisie = self.saisie && n == self.presse_choix;
            if choisie {
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 10.0 * k, accent, 0.32 * op);
            }
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 10.0 * k, lk.fg, if dessus { 0.14 } else { 0.06 } * op);
            let s = r.3 - 10.0 * k;
            self.tuile_copie(c, r.0 + 6.0 * k, r.1 + 5.0 * k, s, op, lk);
            // À droite, sous la souris : l'épingle et la croix.
            let carre = |i: f32| (r.0 + r.2 - 32.0 * k * i, r.1 + 6.0 * k, 28.0 * k, r.3 - 12.0 * k);
            let mut boutons = Vec::new();
            if dessus || choisie {
                boutons.push((carre(1.0), retirer, IC_FERMER, 1.0));
            }
            if dessus || choisie || c.epinglee {
                boutons.push((carre(if dessus || choisie { 2.0 } else { 1.0 }), epingler, IC_EPINGLE, if c.epinglee { 1.0 } else { 0.6 }));
            }
            let tx = r.0 + s + 16.0 * k;
            let large = r.0 + r.2 - 32.0 * k * boutons.len() as f32 - 8.0 * k - tx;
            let titre = fit(&mut self.text, &c.titre, 12.5 * k, large);
            self.label(false, tx, r.1 + 5.0 * k, &titre, 12.5 * k, lk.fg, op);
            let detail = fit(&mut self.text, &c.detail(), 11.0 * k, large);
            self.label(false, tx, r.1 + 22.0 * k, &detail, 11.0 * k, lk.fg, 0.58 * op);
            if e > 0.9 {
                self.buttons.push((r, prendre));
            }
            for (b, act, ic, force) in boutons {
                if self.hover_act == Some(act) {
                    self.canvas.fill_round_rect(b.0, b.1, b.2, b.3, 8.0 * k, lk.fg, 0.16 * op);
                }
                let rgb = if act == epingler && c.epinglee && !choisie { accent } else { lk.fg };
                self.glyph(ic, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, 11.5 * k, rgb, force * op);
                if e > 0.9 {
                    self.buttons.push((b, act));
                }
            }
        }
        if reste > 0 {
            // Petit ascenseur (molette).
            let h = visibles as f32 * pas - 4.0 * k;
            let t = h * visibles as f32 / liste.len() as f32;
            let y = haut + (h - t) * self.presse_defil as f32 / reste as f32;
            self.canvas.fill_round_rect(cx + cw - 3.0 * k, haut, 3.0 * k, h, 1.5 * k, lk.fg, 0.08 * op);
            self.canvas.fill_round_rect(cx + cw - 3.0 * k, y, 3.0 * k, t, 1.5 * k, lk.fg, 0.40 * op);
        }
        // En bas : le mode d'emploi, et tout effacer.
        let cl = tr("Effacer", "Clear");
        let clw = self.text.measure(cl, 12.0 * k) + 20.0 * k;
        self.chip(Act::CopiesVider, (cx + cw - clw, bas + 1.0 * k, clw, 23.0 * k), cl, lk, op, e, None);
        let colle = config::get().presse_coller;
        let aide = match (self.saisie, colle) {
            (true, true) => tr("Entrée : coller · Ctrl + P : épingler · Suppr : retirer", "Enter: paste · Ctrl + P: pin · Del: remove"),
            (true, false) => tr("Entrée : copier · Ctrl + P : épingler · Suppr : retirer", "Enter: copy · Ctrl + P: pin · Del: remove"),
            (false, true) => tr("Clic : coller · Ctrl + clic : copier · Glisse les images", "Click: paste · Ctrl + click: copy · Drag pictures"),
            (false, false) => tr("Clic : copier · Glisse les images et les fichiers", "Click: copy · Drag pictures and files"),
        };
        let aide = fit(&mut self.text, aide, 11.0 * k, cw - clw - 12.0 * k);
        self.label(false, cx, bas + 5.0 * k, &aide, 11.0 * k, lk.fg, 0.55 * op);
    }

    /// Où coller : la fenêtre qui avait le clavier. Ni le bureau, ni une fenêtre de Ferrisdesk.
    fn cible(&self) -> Option<HWND> {
        unsafe {
            let devant = GetForegroundWindow();
            let h = if devant == self.hwnd { HWND(self.avant as *mut c_void) } else { devant };
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let mut b = [0u16; 32];
            let n = GetClassNameW(h, &mut b) as usize;
            let bureau = ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&String::from_utf16_lossy(&b[..n]).as_str());
            (IsWindow(h).as_bool() && pid != std::process::id() && !bureau).then_some(h)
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
            (Act::Settings, IC_CTRL, tr("Réglages", "Settings"), None),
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
            let ton = if on { fg } else { crate::traits::ton(lk.accent, lk.fg) };
            self.glyph_ton(ic, r.0 + 20.0 * k, r.1 + th / 2.0, 15.0 * k, fg, ton, o);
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
        let apps = config::get().ilot_apps.clone();
        let cell = 66.0 * k;
        let cols = ((cw / cell).floor() as usize).max(1);
        let gx = (cw - cols as f32 * cell) / 2.0;
        let all = |_: i32, _: i32| true;
        // Trois rangées visibles ; la molette montre les autres. Le « + » est après la dernière.
        let n = apps.len();
        let rangees = (n + 1).div_ceil(cols);
        self.applis_defil = self.applis_defil.min(rangees.saturating_sub(3));
        let debut = self.applis_defil * cols;
        if rangees > 3 {
            let (haut, piste) = (3.0 * (cell - 8.0 * k), 3.0 * k);
            let part = haut / rangees as f32;
            self.canvas.fill_round_rect(cx + cw + 2.0 * k, cy + part * self.applis_defil as f32, piste, part * 3.0, piste / 2.0, lk.fg, 0.3 * op);
        }
        for idx in debut..=n.min(debut + cols * 3 - 1) {
            let (col, row) = ((idx % cols) as f32, (idx / cols - self.applis_defil) as f32);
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
                let pris = self.deplace.as_ref().is_some_and(|d| !d.pilule && d.id == id);
                self.app_icon(&id, ix, iy, icon_px, op * if pris { 0.3 } else { 1.0 }, lk);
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

    /// Les applis cachées de la zone de notification (Steam, Discord...), comme dans le dock.
    fn page_cachees(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, _) = c;
        let icones = trayhost::icons();
        let cell = 40.0 * k;
        let cols = ((cw / cell) as usize).max(1);
        let n = icones.len().min(cols * 3);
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
        self.label(false, cx + (cw - w) / 2.0, cy + cell * 3.0 + 10.0 * k, &nom, 11.5 * k, lk.fg, 0.7 * op);
    }

    fn icone_notif(&mut self, n: &Notif, x: f32, y: f32, taille: f32, op: f32, lk: &Look) {
        if let Some(img) = &n.icone {
            self.canvas.draw_image(img, x as i32, y as i32, taille as i32, op, &|_, _| true);
        } else {
            self.canvas.fill_round_rect(x, y, taille, taille, taille * 0.24, lk.fg, 0.12 * op);
            self.glyph(IC_NOTIF, x + taille / 2.0, y + taille / 2.0, taille * 0.5, lk.fg, op);
        }
    }

    /// Les notifications de Windows, de la plus récente à la plus ancienne.
    fn page_notifs(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let liste = notifs::liste();
        self.label(true, cx, cy + 2.0 * k, "Notifications", 14.0 * k, lk.fg, op);
        if liste.is_empty() {
            let refuse = notifs::refuse();
            let msg = if refuse {
                tr("Windows ne laisse pas Ferrisdesk lire les notifications.", "Windows does not let Ferrisdesk read notifications.")
            } else {
                tr("Aucune notification.", "No notifications.")
            };
            let w = self.text.measure(msg, 13.0 * k);
            self.glyph(IC_NOTIF, cx + cw / 2.0, cy + 86.0 * k, 30.0 * k, lk.fg, 0.35 * op);
            self.label(false, cx + (cw - w) / 2.0, cy + 116.0 * k, msg, 13.0 * k, lk.fg, 0.65 * op);
            if refuse {
                self.chip(Act::NotifsAcces, (cx + cw / 2.0 - 100.0 * k, cy + 146.0 * k, 200.0 * k, 30.0 * k), tr("Autoriser dans Windows", "Allow in Windows"), lk, op, e, None);
            }
            return;
        }
        notifs::marquer_vues();
        let effacer = tr("Tout effacer", "Clear all");
        let ew = self.text.measure(effacer, 12.0 * k) + 22.0 * k;
        self.chip(Act::NotifsVider, (cx + cw - ew, cy - 2.0 * k, ew, 24.0 * k), effacer, lk, op, e, None);
        let pas = 51.0 * k;
        let visibles = ((ch - 30.0 * k) / pas) as usize;
        let reste = liste.len().saturating_sub(visibles);
        self.notif_defil = self.notif_defil.min(reste);
        for (i, n) in liste.iter().skip(self.notif_defil).take(visibles).enumerate() {
            let r = (cx, cy + 30.0 * k + i as f32 * pas, cw - if reste > 0 { 8.0 * k } else { 0.0 }, pas - 5.0 * k);
            let (ouvrir, retirer) = (Act::NotifOuvrir(n.id), Act::NotifRetirer(n.id));
            let dessus = self.hover_act == Some(ouvrir) || self.hover_act == Some(retirer);
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 10.0 * k, lk.fg, if dessus { 0.14 } else { 0.07 } * op);
            self.icone_notif(n, r.0 + 10.0 * k, r.1 + (r.3 - 26.0 * k) / 2.0, 26.0 * k, op, lk);
            let tx = r.0 + 46.0 * k;
            // À droite : l'heure, remplacée par une croix sous la souris.
            let croix = (r.0 + r.2 - 34.0 * k, r.1 + 6.0 * k, 28.0 * k, r.3 - 12.0 * k);
            let heure = n.heure();
            let hw = self.text.measure(&heure, 11.0 * k).max(24.0 * k);
            if dessus {
                if self.hover_act == Some(retirer) {
                    self.canvas.fill_round_rect(croix.0, croix.1, croix.2, croix.3, 8.0 * k, lk.fg, 0.16 * op);
                }
                self.glyph(IC_FERMER, croix.0 + croix.2 / 2.0, croix.1 + croix.3 / 2.0, 11.0 * k, lk.fg, op);
            } else {
                self.label(false, r.0 + r.2 - 10.0 * k - hw, r.1 + 8.0 * k, &heure, 11.0 * k, lk.fg, 0.55 * op);
            }
            let large = r.0 + r.2 - 20.0 * k - hw - tx;
            let titre = fit(&mut self.bold, &n.titre, 12.5 * k, large);
            self.label(true, tx, r.1 + 7.0 * k, &titre, 12.5 * k, lk.fg, op);
            let detail = match (n.texte.is_empty(), n.appli.is_empty()) {
                (false, false) => format!("{} · {}", n.appli, n.texte),
                (true, _) => n.appli.clone(),
                _ => n.texte.clone(),
            };
            let detail = fit(&mut self.text, &detail, 11.5 * k, large);
            self.label(false, tx, r.1 + 25.0 * k, &detail, 11.5 * k, lk.fg, 0.65 * op);
            if e > 0.9 {
                self.buttons.push((r, ouvrir));
                self.buttons.push((croix, retirer));
            }
        }
        if reste > 0 {
            // Petit ascenseur (molette).
            let (y0, h) = (cy + 30.0 * k, visibles as f32 * pas - 5.0 * k);
            let t = h * visibles as f32 / liste.len() as f32;
            let y = y0 + (h - t) * self.notif_defil as f32 / reste as f32;
            self.canvas.fill_round_rect(cx + cw - 3.0 * k, y0, 3.0 * k, h, 1.5 * k, lk.fg, 0.08 * op);
            self.canvas.fill_round_rect(cx + cw - 3.0 * k, y, 3.0 * k, t, 1.5 * k, lk.fg, 0.40 * op);
        }
    }

    /// Icône d'une appli (raccourci système dessiné, ou icône du programme).
    fn app_icon(&mut self, id: &str, x: f32, y: f32, size: f32, op: f32, lk: &Look) {
        let k = self.k;
        match sys_app(id) {
            Some(_) => {
                crate::dessins::raccourci(&mut self.canvas, id, x, y, size, op);
            }
            None => {
                let item = self.app_icons.entry(id.to_string()).or_insert_with(|| charger_appli(id));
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
            Some(label) => label.into(),
            None => self.app_icons.entry(id.to_string()).or_insert_with(|| charger_appli(id)).name.clone(),
        }
    }

    /// Relit les fenêtres de chaque bureau virtuel. Vrai si l'image change.
    fn lire_bureaux(&mut self) -> bool {
        let f = bureaux::fenetres(&bureaux::etat(), &self.mon);
        let change = f != self.bureaux_fen;
        self.bureaux_fen = f;
        change
    }

    /// Les bureaux virtuels côte à côte ; la molette fait défiler la rangée.
    fn page_bureaux(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, ch) = c;
        let etat = bureaux::etat();
        let n = etat.liste.len();
        // Trois et un bout du suivant : on voit qu'il y en a d'autres.
        let ecart = 12.0 * k;
        if ch < 1.0 {
            return;
        }
        let format = (self.mon.bottom - self.mon.top) as f32 / (self.mon.right - self.mon.left).max(1) as f32;
        // Leur taille est celle du panneau ouvert, qui les découvre en s'ouvrant (mêmes marges que
        // `draw_panel`).
        let ouvert = self.expanded_size();
        let w = (ouvert.0 - 36.0 * k - 3.0 * ecart) / 3.3;
        let h = (w * format).min(ouvert.1 - 66.0 * k - 52.0 * k);
        let pas = w + ecart;
        let plus = 44.0 * k;
        // Où l'on peut défiler, compté en bureaux.
        let total = n as f32 * pas + plus;
        let max = ((total - cw) / pas).max(0.0);
        self.bureaux_but = self.bureaux_but.clamp(0.0, max);
        self.bureaux_x = self.bureaux_x.clamp(0.0, max);
        let marge = 6.0 * k; // place du contour qui dépasse
        let mut t = Canvas::new((cw + 2.0 * marge) as i32, ch as i32);
        let debut = if total < cw { (cw - total) / 2.0 } else { -self.bureaux_x * pas };
        let y = 14.0 * k;
        let bord = cx + cw;
        let tout = |_: i32, _: i32| true;
        // Les vraies fenêtres, en direct ; un schéma pour celles que Windows ne sait pas montrer.
        let mut direct = crate::bureaux_vue::Rangee { rayon: 7.0 * k, opacite: op, taille: (w, h), bas: cy + ch, ..Default::default() };
        for (i, b) in etat.liste.iter().enumerate() {
            let x = debut + i as f32 * pas;
            if x + w < -marge || x > cw + marge {
                continue;
            }
            let survol = self.hover_act == Some(Act::Bureau(i)) || self.hover_act == Some(Act::BureauFermer(i));
            let r = (x + marge, y, w, h);
            let schema: Vec<_> = self.bureaux_fen.get(i).into_iter().flatten().filter(|f| !crate::bureaux_vue::en_direct(self.hwnd, f)).copied().collect();
            bureaux::dessiner_mini(&mut t, r, k, b, &schema, &mut self.fen_icones);
            let ici = i == etat.actuel;
            let (dx, dy) = ((cx - marge) as i32 as f32, cy as i32 as f32); // où `t` est posé
            direct.cartes.push(crate::bureaux_vue::Carte { n: i, place: (dx + r.0, dy + r.1, w, h), fen: self.bureaux_fen.get(i).cloned().unwrap_or_default() });
            bureaux::contour(&mut t, r, 7.0 * k, k, lk.fg, 0.18);
            if ici || survol {
                let d = 3.0 * k;
                bureaux::contour(&mut t, (r.0 - d, r.1 - d, w + 2.0 * d, h + 2.0 * d), 10.0 * k, 2.0 * k, if ici { lk.accent } else { lk.fg }, if ici { 1.0 } else { 0.5 });
            }
            let nom = fit(&mut self.text, &b.nom, 11.5 * k, w);
            let police = if ici { &mut self.bold } else { &mut self.text };
            let nw = police.measure(&nom, 11.5 * k);
            police.draw(&mut t, r.0 + (w - nw) / 2.0, y + h + 9.0 * k, &nom, 11.5 * k, lk.fg, if ici { 1.0 } else { 0.75 }, &tout);
            let vu = |r: R4| -> Option<R4> {
                let (a, b) = (r.0.max(cx - marge), (r.0 + r.2).min(bord + marge));
                (b - a > 4.0 * k).then_some((a, r.1, b - a, r.3))
            };
            if e > 0.9 {
                if let Some(z) = vu((cx + x, cy + y, w, h + 26.0 * k)) {
                    self.buttons.push((z, Act::Bureau(i)));
                }
            }
            if survol && n > 1 {
                let s = 18.0 * k;
                let (fx, fy) = (x + w - s - 4.0 * k, y + 4.0 * k);
                let chaud = self.hover_act == Some(Act::BureauFermer(i));
                t.fill_round_rect(fx + marge, fy, s, s, s / 2.0, if chaud { [232, 17, 35] } else { [30, 30, 36] }, 0.92);
                crate::traits::dessiner(&mut t, IC_FERMER, fx + marge + s / 2.0, fy + s / 2.0, 8.5 * k, [255; 3], [255; 3], 1.0);
                let mut croix = Canvas::new(s.ceil() as i32 + 1, s.ceil() as i32 + 1);
                croix.fill_round_rect(0.0, 0.0, s, s, s / 2.0, if chaud { [232, 17, 35] } else { [30, 30, 36] }, 0.92);
                crate::traits::dessiner(&mut croix, IC_FERMER, s / 2.0, s / 2.0, 8.5 * k, [255; 3], [255; 3], 1.0);
                direct.croix = Some((dx + fx + marge, dy + fy, croix));
                if e > 0.9 {
                    if let Some(z) = vu((cx + fx, cy + fy, s, s)) {
                        self.buttons.push((z, Act::BureauFermer(i)));
                    }
                }
            }
        }
        // En ajouter un.
        let x = debut + n as f32 * pas;
        if x < cw - 4.0 * k {
            let chaud = self.hover_act == Some(Act::BureauNouveau);
            t.fill_round_rect(x + marge, y, plus, h, 7.0 * k, lk.fg, if chaud { 0.2 } else { 0.1 });
            crate::traits::dessiner(&mut t, IC_ADD, x + marge + plus / 2.0, y + h / 2.0, 14.0 * k, lk.fg, lk.fg, 0.9);
            if e > 0.9 {
                self.buttons.push(((cx + x, cy + y, plus.min(cw - x), h), Act::BureauNouveau));
            }
        }
        // Fondu sur les bords quand la rangée continue.
        let (g, d) = (self.bureaux_x > 0.01, self.bureaux_x < max - 0.01);
        let flou = 16.0 * k;
        direct.zone = (cx - marge + if g { flou * 0.6 } else { 0.0 }, bord + marge - if d { flou * 0.6 } else { 0.0 });
        self.bureaux_direct = direct;
        for py in 0..t.h {
            for px in 0..t.w {
                let f = px as f32;
                let mut a = 1.0f32;
                if g {
                    a = a.min(f / flou);
                }
                if d {
                    a = a.min((t.w as f32 - f) / flou);
                }
                self.canvas.blend_premul((cx - marge) as i32 + px, cy as i32 + py, t.px[(py * t.w + px) as usize], op * a);
            }
        }
        // (Pas avant que le panneau soit assez ouvert pour la contenir.)
        if max > 0.0 && y + h + 46.0 * k < ch + 8.0 * k {
            let (lw, ly) = (90.0 * k, cy + y + h + 38.0 * k);
            let part = (cw / total).min(1.0);
            let x0 = cx + (cw - lw) / 2.0;
            self.canvas.fill_round_rect(x0, ly, lw, 3.0 * k, 1.5 * k, lk.fg, 0.12 * op);
            self.canvas.fill_round_rect(x0 + (lw * (1.0 - part)) * self.bureaux_x / max, ly, lw * part, 3.0 * k, 1.5 * k, lk.fg, 0.45 * op);
        }
    }

    fn page_weather(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (cx, cy, cw, _ch) = c;
        let Some(m) = crate::sysinfo::meteo() else {
            let msg = if config::get().meteo_ville.is_empty() {
                tr("Aucune ville choisie.", "No city chosen.")
            } else {
                tr("Météo en cours de chargement…", "Loading the weather…")
            };
            // Le vrai problème, s'il y en a un (ville introuvable, hors ligne…).
            let etat = crate::sysinfo::meteo_status().lock().map(|s| s.clone()).unwrap_or_default();
            let msg = fit(&mut self.text, if etat.is_empty() { msg } else { &etat }, 13.0 * k, cw);
            let w = self.text.measure(&msg, 13.0 * k);
            self.label(false, cx + (cw - w) / 2.0, cy + 46.0 * k, &msg, 13.0 * k, lk.fg, 0.65 * op);
            self.chip(Act::Ville, (cx + cw / 2.0 - 90.0 * k, cy + 80.0 * k, 180.0 * k, 32.0 * k), tr("Choisir ma ville", "Choose my city"), lk, op, e, None);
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
            // Deux lignes : « -10°/-18° » ne tient pas à côté du nom.
            let mid = x0 + colw / 2.0;
            let w = self.text.measure(name, 11.0 * k);
            self.label(false, mid - 6.0 * k - w, cy + 127.0 * k, name, 11.0 * k, lk.fg, 0.6 * op);
            weather_icon(&mut self.canvas, mid + 10.0 * k, cy + 134.0 * k, 14.0 * k, *code, true, lk.fg, op);
            let t = format!("{max:.0}° / {min:.0}°");
            let w = self.text.measure(&t, 11.0 * k);
            self.label(false, mid - w / 2.0, cy + 148.0 * k, &t, 11.0 * k, lk.fg, 0.85 * op);
        }
    }

    /// Applis à mettre à jour (winget), et l'état de Windows Update en bas.
    fn page_maj(&mut self, lk: &Look, c: R4, op: f32, e: f32) {
        let k = self.k;
        let (x, y0, w, h) = c;
        let etat = logiciels::etat();
        let applis = etat.visibles();
        let masquees = logiciels::masquees();
        let vue_masquees = self.maj_masquees && !masquees.is_empty();
        let n = if vue_masquees { masquees.len() } else { applis.len() };
        // En-tête : titre, masquées, « Tout mettre à jour », épingler, chercher de nouveau.
        let titre = match (vue_masquees, n) {
            (true, _) => format!("{} ({n})", tr("Masquées", "Hidden")),
            (_, 0) => tr("Applis", "Apps").to_string(),
            _ => format!("{} ({n})", tr("Applis", "Apps")),
        };
        self.label(true, x, y0 + 3.0 * k, &titre, 13.0 * k, lk.fg, op);
        if !masquees.is_empty() {
            let t = if vue_masquees { tr("Retour", "Back").to_string() } else { format!("{} {}", masquees.len(), if masquees.len() > 1 { tr("masquées", "hidden") } else { tr("masquée", "hidden") }) };
            let r = (x + self.bold.measure(&titre, 13.0 * k) + 8.0 * k, y0 + 2.0 * k, self.text.measure(&t, 11.0 * k) + 14.0 * k, 22.0 * k);
            let hot = self.hover_act == Some(Act::MajVueMasquees);
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, r.3 / 2.0, lk.fg, (if hot { 0.18 } else { 0.07 }) * op);
            self.label(false, r.0 + 7.0 * k, r.1 + r.3 / 2.0 - 11.0 * k * 0.7, &t, 11.0 * k, lk.fg, 0.8 * op);
            if e > 0.9 {
                self.buttons.push((r, Act::MajVueMasquees));
            }
        }
        let b = 26.0 * k;
        let r = (x + w - b, y0, b, b);
        self.icon_button(Act::MajChercher, r, IC_MAJ, 13.0 * k, lk, op * if etat.cherche_applis { 0.4 } else { 1.0 }, e);
        let r = (r.0 - b - 6.0 * k, y0, b, b);
        if config::get().ilot_maj {
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, b / 2.0, reglages::accent(), 0.9 * op);
        }
        // Sur un fond d'accent, le trait de couleur ne se verrait pas.
        let accent = if config::get().ilot_maj { lk.fg } else { lk.accent };
        self.icon_button(Act::EpinglerMaj, r, IC_EPINGLE, 13.0 * k, &Look { accent, ..*lk }, op, e);
        if etat.a_faire() > 0 && !vue_masquees {
            let t = tr("Tout mettre à jour", "Update all");
            let tw = self.text.measure(t, 12.0 * k) + 24.0 * k;
            self.chip(Act::MajTout, (r.0 - tw - 8.0 * k, y0, tw, b), t, lk, op, e, Some(lk.accent));
        }
        // Liste
        let bas = 40.0 * k;
        let (ly, lh) = (y0 + b + 8.0 * k, h - b - bas - 16.0 * k);
        let rh = 38.0 * k;
        let visibles = ((lh / rh) as usize).max(1);
        let reste = n.saturating_sub(visibles);
        self.maj_defil = self.maj_defil.min(reste);
        if n == 0 {
            let (t, o) = match (&etat.erreur_applis, etat.cherche_applis) {
                (_, true) => (tr("Recherche des mises à jour…", "Checking for updates…").to_string(), 0.7),
                (Some(m), _) => (m.clone(), 0.8),
                _ => (tr("Toutes les applis connues de winget sont à jour.", "All apps known to winget are up to date.").to_string(), 0.7),
            };
            let lignes = self.text.wrap2(&t, 12.0 * k, w - 20.0 * k);
            for (i, l) in lignes.iter().enumerate() {
                let tw = self.text.measure(l, 12.0 * k);
                self.label(false, x + (w - tw) / 2.0, ly + lh / 2.0 + (i as f32 * 16.0 - 14.0) * k, l, 12.0 * k, lk.fg, o * op);
            }
        }
        if vue_masquees {
            for (i, (cle, nom)) in masquees.iter().skip(self.maj_defil).take(visibles).enumerate() {
                let r = (x, ly + rh * i as f32, w - if reste > 0 { 10.0 * k } else { 0.0 }, rh - 4.0 * k);
                self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, lk.fg, 0.07 * op);
                let t = tr("Remettre", "Show again");
                let bw = self.text.measure(t, 11.5 * k) + 20.0 * k;
                let br = (r.0 + r.2 - bw - 6.0 * k, r.1 + (r.3 - 23.0 * k) / 2.0, bw, 23.0 * k);
                self.chip(Act::MajRemettre(*cle), br, t, lk, op, e, None);
                let nom = fit(&mut self.bold, nom, 12.0 * k, br.0 - r.0 - 20.0 * k);
                self.label(true, r.0 + 11.0 * k, r.1 + r.3 / 2.0 - 12.0 * k * 0.7, &nom, 12.0 * k, lk.fg, 0.8 * op);
            }
        }
        for (i, a) in applis.iter().skip(self.maj_defil).take(if vue_masquees { 0 } else { visibles }).enumerate() {
            let r = (x, ly + rh * i as f32, w - if reste > 0 { 10.0 * k } else { 0.0 }, rh - 4.0 * k);
            self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 9.0 * k, lk.fg, 0.07 * op);
            let (etiquette, act, coul) = match etat.statuts.get(&a.id) {
                Some(Statut::EnCours) => (tr("Passer", "Skip"), Some(Act::MajPasser), lk.fg),
                Some(Statut::EnFile) => (tr("En attente", "Waiting"), None, lk.fg),
                Some(Statut::Echec(_)) => (tr("Réessayer", "Retry"), Some(Act::MajUne(a.cle())), [255, 159, 10]),
                None => (tr("Mettre à jour", "Update"), Some(Act::MajUne(a.cle())), lk.fg),
            };
            let bw = self.text.measure(etiquette, 11.5 * k) + 20.0 * k;
            // Tout à droite, l'œil barré : ne plus la proposer.
            let en_cours = etat.statuts.get(&a.id) == Some(&Statut::EnCours);
            let m = (r.0 + r.2 - 30.0 * k, r.1 + (r.3 - 23.0 * k) / 2.0, 25.0 * k, 23.0 * k);
            if !en_cours {
                let act = Act::MajMasquer(a.cle());
                let hot = self.hover_act == Some(act);
                if hot {
                    self.canvas.fill_round_rect(m.0, m.1, m.2, m.3, m.3 / 2.0, lk.fg, 0.20 * op);
                }
                self.glyph(IC_MASQUER, m.0 + m.2 / 2.0, m.1 + m.3 / 2.0, 12.5 * k, lk.fg, op * if hot { 1.0 } else { 0.55 });
                if e > 0.9 {
                    self.buttons.push((m, act));
                }
            }
            let br = (m.0 - bw - 3.0 * k, m.1, bw, 23.0 * k);
            if let Some(act) = act {
                let hot = self.hover_act == Some(act);
                self.canvas.fill_round_rect(br.0, br.1, br.2, br.3, br.3 / 2.0, lk.fg, (if hot { 0.24 } else { 0.13 }) * op);
                if e > 0.9 {
                    self.buttons.push((br, act));
                }
            }
            self.label(false, br.0 + 10.0 * k, br.1 + br.3 / 2.0 - 11.5 * k * 0.7, etiquette, 11.5 * k, coul, op * if act.is_some() { 1.0 } else { 0.6 });
            let place = br.0 - r.0 - 20.0 * k;
            let nom = fit(&mut self.bold, &a.nom, 12.0 * k, place);
            self.label(true, r.0 + 11.0 * k, r.1 + 2.5 * k, &nom, 12.0 * k, lk.fg, op);
            let detail = match etat.statuts.get(&a.id) {
                Some(Statut::Echec(m)) => m.clone(),
                Some(Statut::EnCours) => tr("Installation en cours, voir le terminal", "Installing, see the terminal").to_string(),
                _ => format!("{}  →  {}", a.version, a.disponible),
            };
            let detail = fit(&mut self.text, &detail, 10.5 * k, place);
            self.label(false, r.0 + 11.0 * k, r.1 + 17.5 * k, &detail, 10.5 * k, lk.fg, 0.65 * op);
        }
        if reste > 0 {
            let total = visibles as f32 * rh - 4.0 * k;
            let t = total * visibles as f32 / n as f32;
            let y = ly + (total - t) * self.maj_defil as f32 / reste as f32;
            self.canvas.fill_round_rect(x + w - 4.0 * k, y, 3.0 * k, t, 1.5 * k, lk.fg, 0.35 * op);
        }
        // Windows Update : son état, et un clic ouvre sa page dans les Paramètres.
        let r = (x, y0 + h - bas, w, bas);
        let hot = self.hover_act == Some(Act::MajWindows);
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, 11.0 * k, lk.fg, (if hot { 0.17 } else { 0.09 }) * op);
        let q = 7.0 * k;
        for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            self.canvas.fill_round_rect(r.0 + 13.0 * k + i * (q + 1.4 * k), r.1 + bas / 2.0 - q - 0.7 * k + j * (q + 1.4 * k), q, q, 1.0 * k, [60, 150, 245], op);
        }
        let texte = match &etat.windows {
            _ if etat.redemarrage => tr("Redémarrage nécessaire pour finir", "Restart needed to finish").to_string(),
            Some(v) if v.len() > 1 => format!("{} {}", v.len(), tr("mises à jour disponibles", "updates available")),
            Some(v) if v.len() == 1 => tr("1 mise à jour disponible", "1 update available").to_string(),
            _ if etat.cherche_windows => tr("Recherche en cours…", "Checking…").to_string(),
            Some(_) => tr("À jour", "Up to date").to_string(),
            None if etat.erreur_windows => tr("Recherche impossible", "Could not check").to_string(),
            None => "—".to_string(),
        };
        self.label(true, r.0 + 40.0 * k, r.1 + 5.0 * k, "Windows Update", 12.0 * k, lk.fg, op);
        let texte = fit(&mut self.text, &texte, 11.0 * k, w - 120.0 * k);
        self.label(false, r.0 + 40.0 * k, r.1 + 21.0 * k, &texte, 11.0 * k, lk.fg, 0.7 * op);
        let o = tr("Ouvrir", "Open");
        let ow = self.text.measure(o, 11.5 * k);
        self.label(false, r.0 + w - 14.0 * k - ow, r.1 + bas / 2.0 - 11.5 * k * 0.7, o, 11.5 * k, lk.fg, 0.9 * op);
        if e > 0.9 {
            self.buttons.push((r, Act::MajWindows));
        }
    }

    fn present(&mut self) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        if self.rentre > 0.0 {
            // L'image entière glisse vers le haut ; une bande invisible au bord le rappelle.
            let d = ((self.rentre * (self.collapsed_h() + 10.0 * self.k)) as usize).min(h as usize) * w as usize;
            self.canvas.px.copy_within(d.., 0);
            let n = self.canvas.px.len();
            self.canvas.px[n - d..].fill(0);
            let d = (d / (w as usize).max(1)) as f32;
            self.formes.iter_mut().for_each(|f| f.1 -= d);
            self.buttons.clear();
            let large = if self.style() == IlotStyle::Barre { w as f32 } else { self.w.x };
            let x = match config::get().ilot_position {
                _ if self.style() == IlotStyle::Barre => 0.0,
                IlotPosition::Gauche => 0.0,
                IlotPosition::Centre => (w as f32 - large) / 2.0,
                IlotPosition::Droite => w as f32 - large,
            };
            self.hit_band(x, 0.0, large, 2.0);
        }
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
        crate::verre::poser(self.hwnd, c.ilot_effet, config::reste(c.ilot_transparence), &self.formes);
        // (Prise à chaque fois : un dessin sans l'onglet des bureaux les enlève.)
        let direct = std::mem::take(&mut self.bureaux_direct);
        crate::bureaux_vue::direct(self.hwnd, &direct);
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Act> {
        self.buttons.iter().rev().find(|(r, _)| hit(*r, x, y)).map(|(_, a)| *a)
    }

    fn set_vol_from(&mut self, x: f32) {
        if let Some(t) = self.vol_track {
            let v = ((x - t.0) / t.2).clamp(0.0, 1.0);
            media::set_volume(v);
            self.vol = (v, false);
            if !self.expanded {
                self.vol_flash = Some(Instant::now());
            }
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

/// Le nom et l'icône d'une appli épinglée : un fichier, ou une appli du menu Démarrer.
fn charger_appli(id: &str) -> stash::Item {
    match crate::dock::appli_store(id) {
        Some(a) => stash::Item { path: PathBuf::from(id), name: stash::nom_appli(a).unwrap_or_else(|| a.to_string()), icon: stash::icone_appli(a) },
        None => stash::load_item(PathBuf::from(id)),
    }
}

/// Qui se sert du micro et de la caméra.
fn lignes_temoin() -> Vec<String> {
    let u = crate::temoin::usage();
    [(tr("Caméra", "Camera"), &u.camera), (tr("Micro", "Microphone"), &u.micro)].into_iter().filter(|x| !x.1.is_empty()).map(|(q, l)| tr("{} : {}", "{}: {}").replacen("{}", q, 1).replacen("{}", &l.join(", "), 1)).collect()
}

fn texte_proposee() -> &'static str {
    tr("Épingler sur l'îlot…", "Pin to the island…")
}

/// Nom d'un raccourci système de l'onglet Applis (son icône est dans `dessins`).
fn sys_app(id: &str) -> Option<&'static str> {
    Some(match id {
        "sys:calc" => tr("Calculatrice", "Calculator"),
        "sys:taskmgr" => tr("Gestionnaire", "Task Manager"),
        "sys:desktop" => tr("Bureau", "Desktop"),
        "sys:explorer" => tr("Explorateur", "Explorer"),
        "sys:terminal" => "Terminal",
        "sys:capture" => tr("Capture", "Screenshot"),
        "sys:settings" => tr("Paramètres", "Settings"),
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
            // Le Terminal de Windows s'il est installé, sinon l'invite de commandes.
            let wt = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft\\WindowsApps\\wt.exe"));
            extras::run(if wt.is_some_and(|p| p.symlink_metadata().is_ok()) { "wt.exe" } else { "cmd.exe" });
        }
        "sys:capture" => extras::open_uri(w!("ms-screenclip:")),
        "sys:settings" => extras::open_uri(w!("ms-settings:")),
        path => stash::open(std::path::Path::new(path)),
    }
}

/// Nombre affiché à côté de la cloche.
fn nombre(n: usize) -> String {
    if n > 99 { "99+".into() } else { n.to_string() }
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
pub(crate) fn fit(t: &mut Text, s: &str, px: f32, max_w: f32) -> String {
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

/// Montre un menu sous la souris ; l'îlot l'attend sans se replier.
unsafe fn suivre_menu(hwnd: HWND, m: HMENU) -> u32 {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    with(|i| i.menu = true);
    let _ = SetForegroundWindow(hwnd);
    let cmd = crate::menu::suivre(m, TPM_LEFTALIGN, pt, hwnd);
    with(|i| {
        i.menu = false;
        i.left_at = Some(Instant::now()); // la souris qui bouge dessus l'annule
        i.start_anim();
    });
    cmd
}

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
        let cmd = suivre_menu(hwnd, m);
        let _ = DestroyMenu(m);
        cmd
    }
}

// ---------------------------------------------------------------------------
// Épingler une appli depuis ailleurs : la vue des applis, le menu Démarrer de Windows

/// Là où une appli peut être épinglée : l'onglet Applis, à gauche ou à droite de l'heure.
fn places_epingle(c: &mut config::Config) -> [&mut Vec<String>; 3] {
    [&mut c.ilot_apps, &mut c.ilot_pilule_gauche, &mut c.ilot_pilule_droite]
}

/// Les trois places, cochées si l'appli y est déjà. Leurs numéros commencent à `base`.
pub fn menu_epingler(id: &str, base: u32) -> Vec<crate::enclos::Entry<'static>> {
    let mut c = config::Config::clone(&config::get());
    let y_est = places_epingle(&mut c).map(|l| l.iter().any(|a| a.eq_ignore_ascii_case(id)));
    let noms = [tr("Dans l'onglet Applis", "In the Apps tab"), tr("À gauche de l'heure", "Left of the clock"), tr("À droite de l'heure", "Right of the clock")];
    (0..3).map(|n| crate::enclos::Entry::Item(base + n as u32, noms[n], y_est[n])).collect()
}

/// Épingle cette appli à cette place (voir `menu_epingler`), ou l'en retire si elle y est.
pub fn epingler(id: &str, place: usize) {
    config::update(|c| changer_epingle(c, id, place));
    chacun(|i| i.start_anim());
}

fn changer_epingle(c: &mut config::Config, id: &str, place: usize) {
    for (n, l) in places_epingle(c).into_iter().enumerate() {
        let avant = l.len();
        // Une seule fois autour de l'heure : à gauche ou à droite.
        if n == place || (n > 0 && place > 0) {
            l.retain(|a| !a.eq_ignore_ascii_case(id));
        }
        if n == place && l.len() == avant {
            l.push(id.to_string());
        }
    }
}

/// L'îlot de cet endroit de l'écran propose d'épingler cette appli.
pub fn proposer(id: &str, x: i32, y: i32) {
    let tous = ilots();
    let ici = IL.with(|s| s.try_borrow().ok().and_then(|g| g.iter().find(|i| unsafe { PtInRect(&i.mon, POINT { x, y }) }.as_bool()).map(|i| i.hwnd)));
    let Some(h) = ici.or(tous.first().copied()) else { return };
    let _p = pour(h);
    with(|i| {
        i.proposee = Some((Instant::now(), id.to_string()));
        i.signaler(PROPOSEE_MS as u64);
    });
}

/// Clic sur la proposition : où l'épingler ?
fn choisir_place(hwnd: HWND) {
    let Some((_, id)) = with(|i| i.proposee.take()).flatten() else { return };
    with(|i| i.menu = true);
    let n = crate::enclos::show_menu(hwnd, &menu_epingler(&id, 1));
    with(|i| {
        i.menu = false;
        i.left_at = Some(Instant::now());
        i.start_anim();
    });
    if n > 0 {
        epingler(&id, n as usize - 1);
    }
}

/// Clic droit sur une appli : ouvrir, l'épingler à côté de l'heure, la retirer.
fn app_menu(hwnd: HWND, id: &str) {
    let c = config::get();
    let (left, right) = (c.ilot_pilule_gauche.iter().any(|x| x == id), c.ilot_pilule_droite.iter().any(|x| x == id));
    // Les raccourcis système restent toujours dans la liste.
    let in_list = c.ilot_apps.iter().any(|x| x == id) && !config::APPLIS_SYSTEME.contains(&id);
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

/// Sous l'image qui vient d'être copiée.
fn texte_image() -> &'static str {
    tr("Glisse-la où tu veux", "Drag it anywhere")
}

/// L'îlot ne prend jamais le clavier de lui-même : seulement pour chercher une copie.
/// (Hors d'un `with` : Windows nous envoie des messages pendant l'appel.)
fn prendre_clavier(hwnd: HWND) {
    let avant = unsafe { GetForegroundWindow() };
    if avant != hwnd {
        crate::dock::activate(hwnd);
        with(|i| i.avant = avant.0 as isize);
    }
    let pris = unsafe { GetForegroundWindow() } == hwnd;
    with(|i| {
        i.saisie = pris;
        i.start_anim();
    });
}

/// Rend le clavier à la fenêtre d'avant, si nous l'avons encore.
fn rendre_clavier(hwnd: HWND) {
    let avant = with(|i| {
        i.saisie = false;
        i.avant
    });
    let h = HWND(avant.unwrap_or(0) as *mut c_void);
    unsafe {
        if GetForegroundWindow() == hwnd && IsWindow(h).as_bool() {
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Remet une copie dans le presse-papiers, puis la colle dans la fenêtre d'avant.
fn reprendre(hwnd: HWND, id: u64, coller: bool) {
    let cible = with(|i| i.cible()).flatten();
    if !copies::remettre(hwnd, id) {
        return;
    }
    let coller = coller && config::get().presse_coller && cible.is_some();
    let clavier = with(|i| {
        i.clip_flash = Some(Instant::now());
        if coller || i.saisie {
            i.expanded = false;
            i.left_at = Some(Instant::now());
        }
        i.coller = cible.filter(|_| coller).map(|h| (h.0 as isize, Instant::now()));
        i.start_anim();
        i.saisie
    });
    if clavier == Some(true) || unsafe { GetForegroundWindow() } == hwnd {
        rendre_clavier(hwnd);
    }
    if coller {
        unsafe { SetTimer(hwnd, COLLER_TIMER, 25, None) };
    }
}

/// Appuie sur Ctrl + V dès que la fenêtre a le clavier et que tout est relâché : une touche
/// encore tenue (Entrée, Ctrl…) changerait ce qu'elle reçoit.
fn coller(hwnd: HWND) {
    let Some((cible, depuis)) = with(|i| i.coller).flatten() else {
        unsafe {
            let _ = KillTimer(hwnd, COLLER_TIMER);
        }
        return;
    };
    let tenue = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_RETURN, VK_LBUTTON].iter().any(|v| unsafe { GetAsyncKeyState(v.0 as i32) } < 0);
    let prete = !tenue && unsafe { GetForegroundWindow() }.0 as isize == cible && depuis.elapsed().as_millis() > 60;
    if prete || depuis.elapsed().as_millis() > 1500 {
        with(|i| i.coller = None);
        if prete {
            extras::keys(&[VK_CONTROL.0, b'V' as u16]);
        }
    }
}

/// Une touche, pendant qu'on cherche. Vrai si elle a servi.
fn touche_presse(hwnd: HWND, vk: VIRTUAL_KEY) -> bool {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let choisie = with(|i| i.copies_visibles().get(i.presse_choix).map(|c| c.id)).flatten();
    match vk {
        VK_RETURN => {
            if let Some(id) = choisie {
                reprendre(hwnd, id, !ctrl);
            }
            return true;
        }
        VK_ESCAPE => {
            with(|i| {
                if i.cherche.is_empty() {
                    i.expanded = false;
                    i.left_at = Some(Instant::now());
                } else {
                    i.cherche.clear();
                }
                i.start_anim();
            });
            return true;
        }
        _ => {}
    }
    with(|i| {
        let mut n = i.presse_choix as isize;
        match vk {
            VK_UP => n -= 1,
            VK_DOWN => n += 1,
            VK_PRIOR => n -= 6,
            VK_NEXT => n += 6,
            VK_TAB => {
                let g = [Filtre::Tout, Filtre::Textes, Filtre::Images, Filtre::Fichiers];
                let p = g.iter().position(|f| *f == i.filtre).unwrap_or(0);
                let arriere = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                i.filtre = g[(p + if arriere { 3 } else { 1 }) % 4];
                n = 0;
            }
            VK_DELETE => choisie.into_iter().for_each(copies::retirer),
            VK_P if ctrl => {
                choisie.into_iter().for_each(copies::epingler);
                // Elle a changé de place dans la liste : on la suit.
                n = i.copies_visibles().iter().position(|c| Some(c.id) == choisie).unwrap_or(0) as isize;
            }
            _ => return false,
        }
        let dernier = i.copies_visibles().len() as isize - 1;
        i.presse_choix = n.clamp(0, dernier.max(0)) as usize;
        // La ligne choisie reste visible (six lignes à la fois).
        i.presse_defil = i.presse_defil.clamp((i.presse_choix + 1).saturating_sub(6), i.presse_choix);
        i.start_anim();
        true
    })
    .unwrap_or(false)
}

/// Clic droit sur une copie.
fn copie_menu(hwnd: HWND, id: u64) {
    let Some(c) = copies::une(id) else { return };
    let devant = unsafe { GetForegroundWindow() };
    if devant != hwnd {
        with(|i| i.avant = devant.0 as isize); // le menu nous donne le clavier
    }
    let mut e = vec![(1, tr("Coller", "Paste").to_string(), false), (2, tr("Copier", "Copy").to_string(), false)];
    if c.lien().is_some() || !matches!(c.contenu, Contenu::Texte(_)) {
        e.push((3, tr("Ouvrir", "Open").to_string(), false));
    }
    if !matches!(c.contenu, Contenu::Texte(_)) {
        e.push((4, tr("Afficher dans l'Explorateur", "Show in File Explorer").to_string(), false));
    }
    e.push((0, String::new(), false));
    e.push((5, tr("Épingler", "Pin").to_string(), c.epinglee));
    e.push((6, tr("Retirer", "Remove").to_string(), false));
    let fichier = || copies::fichiers(id).and_then(|v| v.into_iter().next());
    match popup(hwnd, &e) {
        n @ 1..=2 => {
            if n == 1 || with(|i| i.saisie) != Some(true) {
                rendre_clavier(hwnd);
            }
            // (Demandé en toutes lettres : même si un simple clic ne fait que copier.)
            reprendre(hwnd, id, n == 1);
        }
        3 => match c.lien() {
            Some(l) => extras::run(l),
            None => fichier().into_iter().for_each(|p| stash::open(&p)),
        },
        4 => fichier().into_iter().for_each(|p| stash::reveal(&p)),
        5 => copies::epingler(id),
        6 => copies::retirer(id),
        _ => {}
    }
    chacun(|i| i.start_anim());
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

/// Bouton « + » de l'onglet Applis : choisir un programme.
fn ajouter_appli(hwnd: HWND) {
    let pick = stash::pick_file(hwnd, tr("Ajouter une appli", "Add an app"), tr("Programmes et raccourcis", "Programs and shortcuts"), "*.exe;*.lnk;*.url;*.bat;*.cmd");
    if let Some(p) = pick.map(|p| p.display().to_string()) {
        config::update(|c| {
            if !c.ilot_apps.contains(&p) {
                c.ilot_apps.push(p);
            }
        });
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
        entries.push((0, String::new(), false));
    }
    entries.push((1, tr("Réglages de l'îlot…", "Island settings…").into(), false));
    entries.push((2, tr("Masquer l'îlot", "Hide the island").into(), false));
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        for (id, label, checked) in &entries {
            let wl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
            let flags = match (*id, *checked) {
                (0, _) => MF_SEPARATOR,
                (_, true) => MF_STRING | MF_CHECKED,
                _ => MF_STRING,
            };
            let _ = AppendMenuW(m, flags, *id as usize, windows::core::PCWSTR(wl.as_ptr()));
        }
        let cmd = suivre_menu(hwnd, m);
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
            1 => reglages::open_tab(reglages::onglet::ILOT),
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
    if msg == WM_WINDOWPOSCHANGED {
        crate::verre::suivre(hwnd);
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            crate::bureaux_vue::direct_cacher(hwnd, false);
        }
    }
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
                    // Refermé alors qu'il avait le clavier : la fenêtre d'avant le retrouve.
                    let fini = with(|i| {
                        i.tick();
                        i.saisie && !(i.expanded && i.page == P_PRESSE)
                    });
                    if fini == Some(true) {
                        rendre_clavier(hwnd);
                    }
                } else if wp.0 == COLLER_TIMER {
                    coller(hwnd);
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
            WM_ISLAND_NOTIF => {
                let neuve = notifs::liste().into_iter().find(|n| wp.0 != 0 && n.id == wp.0 as u32);
                let annoncer = config::get().ilot_notif_annonce;
                chacun(|i| {
                    if let Some(n) = neuve.clone().filter(|_| annoncer && !i.expanded) {
                        i.annonce = Some((Instant::now(), n));
                        i.signaler(ANNONCE_MS as u64);
                    }
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_ISLAND_VILLE => {
                reglages::ouvrir_ville();
                LRESULT(0)
            }
            WM_ISLAND_MAJ => {
                chacun(|i| {
                    if (i.expanded && i.page == P_MAJ) || config::get().ilot_maj {
                        i.start_anim();
                    }
                });
                LRESULT(0)
            }
            WM_ISLAND_REGLAGES => {
                reglages::open();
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
                copies::lire(hwnd, WM_ISLAND_COPIE);
                LRESULT(0)
            }
            WM_ISLAND_COPIE => {
                let c = config::get();
                let id = wp.0 as u64;
                let image = c.presse_images && copies::une(id).is_some_and(|c| matches!(c.contenu, Contenu::Image(..)));
                chacun(|i| {
                    if image && !(i.expanded && i.page == P_PRESSE) {
                        i.image_copiee = Some((Instant::now(), id));
                        i.signaler(IMAGE_MS as u64);
                    } else if id != 0 && c.ilot_bulle_copie {
                        i.clip_flash = Some(Instant::now());
                        i.signaler(1500);
                    }
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_KEYDOWN if with(|i| i.saisie) == Some(true) && touche_presse(hwnd, VIRTUAL_KEY(wp.0 as u16)) => LRESULT(0),
            WM_CHAR if with(|i| i.saisie) == Some(true) => {
                with(|i| {
                    match wp.0 as u32 {
                        8 => {
                            i.cherche.pop();
                        }
                        c @ 32.. if c != 127 && i.cherche.len() < 100 => i.cherche.extend(char::from_u32(c)),
                        _ => return,
                    }
                    (i.presse_choix, i.presse_defil) = (0, 0);
                    i.start_anim();
                });
                LRESULT(0)
            }
            // Une autre fenêtre a pris le clavier : l'îlot se replie.
            WM_KILLFOCUS => {
                with(|i| {
                    if i.saisie {
                        i.saisie = false;
                        if !i.hover {
                            i.left_at = Some(Instant::now());
                        }
                        i.start_anim();
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt(lp);
                // Une image ou des fichiers copiés : pareil.
                let copie = with(|i| match i.press {
                    Some((Act::Copie(id) | Act::ImageCopiee(id), sx, sy)) if (wp.0 & 1) != 0 && (x - sx).abs() + (y - sy).abs() > 6.0 => {
                        i.press = None;
                        Some(id)
                    }
                    _ => None,
                })
                .flatten();
                if let Some(f) = copie.and_then(copies::fichiers) {
                    stash::drag_out(hwnd, &f);
                    with(|i| {
                        i.image_copiee = None;
                        i.start_anim();
                    });
                    return LRESULT(0);
                }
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
                    if i.deplace.is_some() {
                        i.deplacer(x, y);
                        i.start_anim();
                        return;
                    }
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
                // Ctrl enfoncé sur une appli épinglée : on la déplace.
                let prise = wp.0 & 0x0008 != 0
                    && with(|i| {
                        i.deplace = match i.button_at(x, y) {
                            Some(Act::App(n)) => config::get().ilot_apps.get(n).cloned().map(|id| Deplace { id, pilule: false, x, y }),
                            Some(Act::PillApp(n)) => i.pill_apps.get(n).cloned().map(|id| Deplace { id, pilule: true, x, y }),
                            _ => None,
                        };
                        i.start_anim();
                        i.deplace.is_some()
                    }) == Some(true);
                if prise {
                    SetCapture(hwnd);
                    return LRESULT(0);
                }
                if let Some(Act::Notif(n)) = with(|i| i.button_at(x, y)).flatten() {
                    clic_notif(n, false);
                    return LRESULT(0);
                }
                if with(|i| i.button_at(x, y) == Some(Act::CopieChercher)) == Some(true) {
                    prendre_clavier(hwnd);
                    return LRESULT(0);
                }
                if with(|i| i.button_at(x, y) == Some(Act::Proposee)) == Some(true) {
                    choisir_place(hwnd);
                    return LRESULT(0);
                }
                if with(|i| i.button_at(x, y) == Some(Act::AppAdd)).unwrap_or(false) {
                    with(|i| i.menu = true);
                    ajouter_appli(hwnd);
                    with(|i| {
                        i.menu = false;
                        i.left_at = Some(Instant::now());
                        i.start_anim();
                    });
                    return LRESULT(0);
                }
                with(|i| {
                    let k = i.k;
                    if let Some(a) = i.button_at(x, y) {
                        if matches!(a, Act::ShelfItem(_) | Act::Copie(_) | Act::ImageCopiee(_)) {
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
                            i.page = i.page_ouverture();
                            i.preparer();
                        }
                    }
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = pt(lp);
                if with(|i| i.deplace.take().is_some()) == Some(true) {
                    let _ = ReleaseCapture();
                    media::prevenir(); // les îlots des autres écrans suivent
                    return LRESULT(0);
                }
                // Une copie : on la colle. L'image sous l'îlot : on ouvre l'historique.
                let copie = with(|i| match i.press {
                    Some((a @ (Act::Copie(_) | Act::ImageCopiee(_)), ..)) => {
                        i.press = None;
                        Some(a).filter(|_| i.button_at(x, y) == Some(a))
                    }
                    _ => None,
                })
                .flatten();
                match copie {
                    Some(Act::Copie(id)) => reprendre(hwnd, id, wp.0 & 0x0008 == 0),
                    Some(_) => {
                        with(|i| {
                            i.image_copiee = None;
                            i.perform(Act::Ouvrir(P_PRESSE));
                        });
                    }
                    None => {}
                }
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
            0x0215 /* WM_CAPTURECHANGED */ => {
                with(|i| {
                    if i.deplace.take().is_some() {
                        i.start_anim();
                    }
                });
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
                    (a, id, path)
                });
                match target {
                    Some((Some(Act::Copie(id) | Act::ImageCopiee(id)), ..)) => copie_menu(hwnd, id),
                    Some((Some(Act::App(_)) | Some(Act::PillApp(_)), Some(id), _)) => app_menu(hwnd, &id),
                    Some((Some(Act::ShelfItem(n)), _, Some(p))) => shelf_menu(hwnd, n, &p),
                    _ => island_menu(hwnd),
                }
                LRESULT(0)
            }
            // Sur la liste des notifications, la molette la fait défiler.
            WM_MOUSEWHEEL if with(|i| i.expanded && i.page == P_NOTIFS) == Some(true) => {
                let haut = ((wp.0 >> 16) & 0xFFFF) as i16 > 0;
                with(|i| {
                    i.notif_defil = if haut { i.notif_defil.saturating_sub(1) } else { i.notif_defil + 1 };
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL if with(|i| i.expanded && i.page == P_BUREAUX) == Some(true) => {
                let d = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                with(|i| {
                    i.bureaux_but += if msg == WM_MOUSEHWHEEL { d } else { -d };
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL if with(|i| i.expanded && i.page == P_PRESSE) == Some(true) => {
                let haut = ((wp.0 >> 16) & 0xFFFF) as i16 > 0;
                with(|i| {
                    i.presse_defil = if haut { i.presse_defil.saturating_sub(1) } else { i.presse_defil + 1 };
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL if with(|i| i.expanded && i.page == P_MAJ) == Some(true) => {
                let haut = ((wp.0 >> 16) & 0xFFFF) as i16 > 0;
                with(|i| {
                    i.maj_defil = if haut { i.maj_defil.saturating_sub(1) } else { i.maj_defil + 1 };
                    i.start_anim();
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL if with(|i| i.expanded && i.page == P_APPLIS) == Some(true) => {
                let haut = ((wp.0 >> 16) & 0xFFFF) as i16 > 0;
                with(|i| {
                    i.applis_defil = if haut { i.applis_defil.saturating_sub(1) } else { i.applis_defil + 1 };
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
                let on_apps = with(|i| i.expanded && i.page == P_APPLIS).unwrap_or(false);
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
                        i.page = P_ETAGERE;
                        i.hold_open(2);
                    });
                }
                LRESULT(0)
            }
            WM_ISLAND_PLACE => {
                if wp.0 as u32 == ABN_POSCHANGED {
                    with(|i| i.reserver());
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
                    i.reserver();
                    i.start_anim();
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// L'îlot replié de l'écran principal, dessiné hors écran (image du README).
#[cfg(test)]
pub(crate) fn vitrine() -> Canvas {
    let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
    i.clock = clock_text(false);
    i.relayout();
    let (w, h) = i.target();
    (i.w.x, i.h.x) = (w, h);
    i.draw();
    i.canvas
}

/// L'îlot replié (0), puis chaque image de son ouverture sur cette page, avec son vrai ressort.
#[cfg(test)]
pub(crate) fn vitrine_ouverture(lecture: bool, titre: &str, artiste: &str) -> Vec<Canvas> {
    let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
    i.clock = clock_text(false);
    i.media = Media { title: titre.into(), artist: artiste.into(), playing: true, art: None };
    i.vol = (0.62, false);
    i.relayout();
    (i.w.x, i.h.x) = i.target();
    let photo = |i: &mut Island| {
        i.draw();
        let mut c = Canvas::new(i.canvas.w, i.canvas.h);
        c.px.copy_from_slice(&i.canvas.px);
        c
    };
    let mut out = vec![photo(&mut i)];
    (i.page, i.expanded) = (if lecture { P_LECTURE } else { P_HEURE }, true);
    for _ in 0..90 {
        let (w, h) = i.target();
        let bouge = [i.w.step(w), i.h.step(h), i.open.step(100.0)];
        out.push(photo(&mut i));
        if bouge == [false; 3] {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque onglet et chaque forme repliée, hors écran, avec des données inventées :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_ilot -- --ignored`
    /// (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    fn mots_de_passe() {
        for t in ["Tr0ub4dor&3", "kL9-xx_2Pq"] {
            assert!(ressemble_mot_de_passe(t), "{t}");
        }
        for t in ["bonjour", "Rendez-vous à 18 h", "0612345678", "Ferrisdesk"] {
            assert!(!ressemble_mot_de_passe(t), "{t}");
        }
    }

    #[test]
    #[ignore]
    fn rendu_ilot() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        notifs::tests::exemples();
        let faire = |nom: &str, page: Option<u8>, f: &dyn Fn(&mut config::Config), g: &dyn Fn(&mut Island)| {
            config::update(|c| {
                *c = config::Config { ilot_meteo: true, ilot_taille: 140, ilot_date: true, ilot_couleur: Couleur::Graphite, ilot_opacite: 80, ..Default::default() };
                c.ilot_pilule_droite = vec!["sys:calc".into()];
                c.ilot_pilule_gauche = vec!["sys:explorer".into(), "sys:terminal".into()];
                f(c);
            });
            let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
            i.clock = clock_text(config::get().ilot_secondes);
            i.media = Media { title: "Nom du morceau".into(), artist: "Artiste".into(), playing: true, art: None };
            g(&mut i);
            i.relayout();
            if let Some(p) = page {
                (i.page, i.expanded, i.open.x) = (p, true, 100.0);
            }
            let (w, h) = i.target();
            (i.w.x, i.h.x) = (w, h);
            if let Some((quoi, w, h)) = i.langue_voulue() {
                (i.langue, i.langue_w.x, i.langue_h.x) = (quoi, w, h);
            }
            i.draw();
            crate::render::enregistrer(&i.canvas, nom);
            i.buttons
        };
        let rien = |_: &mut config::Config| {};
        let b = faire("onglet_heure", Some(P_HEURE), &rien, &|_| {});
        assert!(b.iter().any(|b| b.1 == Act::Mois(1)));
        let onglets: Vec<u8> = b.iter().filter_map(|b| if let Act::Tab(p) = b.1 { Some(p) } else { None }).collect();
        assert_eq!(onglets, [P_ACCUEIL, P_NOTIFS, P_METEO, P_HEURE, P_APPLIS, P_LECTURE, P_MINUTEUR, P_ETAGERE, P_PRESSE, P_BUREAUX, P_MAJ, P_CONTROLES]);
        let b = faire("onglet_notifs", Some(P_NOTIFS), &rien, &|i| i.hover_act = Some(Act::NotifOuvrir(2)));
        assert_eq!(b.iter().filter(|b| matches!(b.1, Act::NotifRetirer(_))).count(), 4);
        for (nom, p) in [("lecture", P_LECTURE), ("applis", P_APPLIS), ("meteo", P_METEO), ("controles", P_CONTROLES), ("minuteur", P_MINUTEUR)] {
            faire(&format!("onglet_{nom}"), Some(p), &rien, &|_| {});
        }
        // Bureaux virtuels : un seul, puis six avec des fenêtres inventées, au début et à la fin.
        let fen = |v: &[[f32; 4]]| v.iter().map(|p| bureaux::Fenetre { hwnd: 0, place: *p }).collect::<Vec<_>>();
        let exemple = vec![fen(&[[0.1, 0.1, 0.5, 0.6], [0.4, 0.3, 0.55, 0.6]]), fen(&[[0.0, 0.0, 1.0, 0.95]]), vec![], fen(&[[-0.2, 0.2, 0.6, 0.5]])];
        bureaux::tests::exemples(1, 0);
        let b = faire("onglet_bureaux1", Some(P_BUREAUX), &rien, &|i| i.hover_act = Some(Act::Bureau(0)));
        assert!(b.iter().any(|b| b.1 == Act::BureauNouveau) && !b.iter().any(|b| matches!(b.1, Act::BureauFermer(_))), "on ne ferme pas le dernier");
        bureaux::tests::exemples(6, 1);
        let b = faire("onglet_bureaux", Some(P_BUREAUX), &rien, &|i| (i.bureaux_fen, i.hover_act) = (exemple.clone(), Some(Act::Bureau(2))));
        let vus = b.iter().filter(|b| matches!(b.1, Act::Bureau(_))).count();
        assert!((3..=4).contains(&vus) && b.iter().any(|b| b.1 == Act::BureauFermer(2)), "{vus} vus");
        let b = faire("onglet_bureaux_fin", Some(P_BUREAUX), &rien, &|i| (i.bureaux_x, i.bureaux_but) = (99.0, 99.0));
        assert!(b.iter().any(|b| b.1 == Act::BureauNouveau));
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("bureaux_{nom}"), None, &|c| c.ilot_style = style, &|_| {});
            assert!(b.iter().any(|b| b.1 == Act::Ouvrir(P_BUREAUX)));
        }
        for (nom, effet) in [("depoli", Effet::VerreDepoli), ("clair", Effet::VerreTransparent)] {
            faire(&format!("effet_{nom}"), Some(P_HEURE), &|c| (c.ilot_effet, c.ilot_opacite) = (effet, 35), &|_| {});
        }
        logiciels::tests::exemples();
        let b = faire("onglet_maj", Some(P_MAJ), &rien, &|i| i.hover_act = Some(Act::MajWindows));
        // Celles en cours ou en attente n'ont plus de bouton.
        assert_eq!(b.iter().filter(|b| matches!(b.1, Act::MajUne(_))).count(), 2, "visibles : une en cours, une en attente, une à faire, une à réessayer");
        assert!([Act::MajTout, Act::MajChercher, Act::MajWindows].iter().all(|a| b.iter().any(|b| b.1 == *a)));
        // Une appli masquée n'est plus dans la liste, mais dans la sienne ; l'icône compte le reste.
        let b = faire("onglet_maj_masquee", Some(P_MAJ), &|c| (c.maj_masquees, c.ilot_maj) = (vec!["Demo.Harbor".into()], true), &|_| {});
        assert!(b.iter().any(|b| b.1 == Act::MajVueMasquees));
        assert_eq!(logiciels::etat().compte(), 4 + 2);
        let b = faire("onglet_maj_vue", Some(P_MAJ), &|c| c.maj_masquees = vec!["Demo.Harbor".into()], &|i| i.maj_masquees = true);
        assert_eq!(b.iter().filter(|b| matches!(b.1, Act::MajRemettre(_))).count(), 1);
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("maj_{nom}"), None, &|c| (c.ilot_style, c.ilot_maj) = (style, true), &|_| {});
            assert!(b.iter().any(|b| b.1 == Act::Ouvrir(P_MAJ)));
        }
        faire("onglet_maj_fin", Some(P_MAJ), &|c| c.ilot_taille = 100, &|i| i.maj_defil = 9);
        crate::sysinfo::exemple_meteo();
        faire("onglet_meteo2", Some(P_METEO), &rien, &|_| {});
        faire("onglet_meteo_petit", Some(P_METEO), &|c| c.ilot_taille = 100, &|_| {});
        faire("onglet_lecture_vide", Some(P_LECTURE), &|c| (c.ilot_media, c.ilot_couleur) = (false, Couleur::Clair), &|i| i.media = Media::default());
        for (nom, s) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            notifs::tests::exemples();
            let b = faire(nom, None, &|c| c.ilot_style = s, &|_| {});
            // La cloche est à gauche de l'heure.
            let x = |p| b.iter().find(|b| b.1 == Act::Ouvrir(p)).unwrap().0 .0;
            assert!(x(P_NOTIFS) < x(P_HEURE));
            // La météo, entre les deux.
            crate::sysinfo::exemple_meteo();
            let b = faire(&format!("meteo_{nom}"), None, &|c| c.ilot_style = s, &|_| {});
            let x = |p| b.iter().find(|b| b.1 == Act::Ouvrir(p)).unwrap().0 .0;
            assert!(x(P_NOTIFS) < x(P_METEO) && x(P_METEO) < x(P_HEURE));
        }
        crate::sysinfo::simuler(crate::perf::tests::exemple());
        for (nom, s) in [("perf_pilule", IlotStyle::Pilule), ("perf_encoche", IlotStyle::Encoche), ("perf_barre", IlotStyle::Barre)] {
            faire(nom, None, &|c| (c.ilot_style, c.ilot_perf) = (s, true), &|_| {});
            // Énorme : des mesures disparaissent, l'îlot reste entier sur l'écran.
            faire(&format!("{nom}_max"), None, &|c| (c.ilot_style, c.ilot_perf, c.ilot_taille) = (s, true, 220), &|i| {
                i.relayout();
                let (w, _) = i.target();
                assert!(s == IlotStyle::Barre || w + 32.0 * i.k <= (i.mon.right - i.mon.left) as f32);
            });
        }
        // Sur chaque écran : l'îlot et ses congés tiennent dans sa fenêtre, et elle sur l'écran.
        config::update(|c| (c.ilot_style, c.ilot_perf, c.ilot_taille) = (IlotStyle::Encoche, true, 140));
        for (n, e) in ecrans::tous().iter().enumerate() {
            let mut i = Island::nouveau(HWND::default(), &e.cle);
            i.clock = clock_text(false);
            i.media = Media { title: "Nom du morceau".into(), playing: true, ..Default::default() };
            i.relayout();
            i.w.x = i.target().0;
            i.h.x = i.collapsed_h();
            i.draw();
            println!("{} px : îlot {:.0}, fenêtre {}, {} mesure(s)", i.mon.right - i.mon.left, i.w.x, i.canvas.w, i.tuiles_perf().len());
            assert!(i.w.x + 16.0 * i.k <= i.canvas.w as f32 && i.win.0 >= i.mon.left && i.win.0 + i.win.2 <= i.mon.right);
            crate::render::enregistrer(&i.canvas, &format!("perf_ecran{n}"));
        }
        faire("rentre", None, &rien, &|i| i.rentre = 0.6);
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("annonce_{nom}"), None, &|c| c.ilot_style = style, &|i| i.annonce = Some((Instant::now(), notifs::liste()[0].clone())));
            // Sous l'îlot, pas sur sa ligne.
            assert!(b.iter().any(|b| matches!(b.1, Act::NotifOuvrir(_)) && b.0 .1 > 30.0));
            faire(&format!("volume_{nom}"), None, &|c| c.ilot_style = style, &|i| (i.vol, i.vol_flash) = ((0.62, false), Some(Instant::now())));
        }
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("proposee_{nom}"), None, &|c| c.ilot_style = style, &|i| {
                i.app_icons.insert("demo".into(), stash::Item { name: "Notely".into(), ..stash::load_item(r"C:\Windows\notepad.exe".into()) });
                i.proposee = Some((Instant::now(), "demo".into()));
            });
            assert!(b.iter().any(|b| b.1 == Act::Proposee && b.0 .1 > 30.0));
        }
        // Micro et caméra en cours, selon la forme ; les noms sous la souris.
        crate::temoin::inventer(crate::temoin::Usage { micro: vec!["Appel vidéo".into(), "Dictaphone".into()], camera: vec!["Appel vidéo".into()] });
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("temoin_{nom}"), None, &|c| c.ilot_style = style, &|i| i.hover_act = Some(Act::Temoin));
            assert!(b.iter().any(|b| b.1 == Act::Temoin));
        }
        assert!(!faire("temoin_sans", None, &|c| c.ilot_temoin = false, &|_| {}).iter().any(|b| b.1 == Act::Temoin));
        crate::temoin::inventer(Default::default());
        // Accueil : sans rien, puis avec tout ; chaque ligne ouvre son onglet.
        let b = faire("accueil_vide", Some(P_ACCUEIL), &rien, &|i| i.media = Media::default());
        assert!(!b.iter().any(|b| b.1 == Act::Play));
        assert!(!faire("accueil_sans", Some(P_HEURE), &|c| c.ilot_accueil = false, &|_| {}).iter().any(|b| b.1 == Act::Tab(P_ACCUEIL)));
        // Presse-papiers : vide, puis avec des copies inventées.
        faire("onglet_presse_vide", Some(P_PRESSE), &rien, &|_| {});
        let ids = copies::tests::exemples();
        for (nom, taille, clair) in [("accueil", 140, false), ("accueil_clair", 100, true)] {
            let b = faire(nom, Some(P_ACCUEIL), &|c| {
                c.ilot_taille = taille;
                c.ilot_couleur = if clair { Couleur::Clair } else { Couleur::Graphite };
            }, &|i| {
                crate::agenda::exemple();
                i.hover_act = Some(Act::Tab(P_NOTIFS));
                if clair {
                    i.perform(Act::Start(5));
                }
            });
            for p in [P_LECTURE, P_HEURE, P_NOTIFS, P_PRESSE] {
                assert!(b.iter().any(|b| b.1 == Act::Tab(p) && b.0 .2 > 390.0 * taille as f32 / 100.0), "ligne {p}");
            }
            assert!(b.iter().any(|b| b.1 == Act::Play));
        }
        crate::agenda::vider();
        let b = faire("onglet_presse", Some(P_PRESSE), &rien, &|i| i.hover_act = Some(Act::Copie(ids[2])));
        assert_eq!(b.iter().filter(|b| matches!(b.1, Act::Copie(_))).count(), 6, "six lignes");
        assert!(b.iter().any(|b| b.1 == Act::CopieEpingler(ids[0])) && b.iter().any(|b| b.1 == Act::CopieRetirer(ids[2])));
        let b = faire("onglet_presse_fin", Some(P_PRESSE), &|c| c.ilot_couleur = Couleur::Clair, &|i| (i.presse_defil, i.saisie, i.presse_choix) = (99, true, 6));
        assert!(b.iter().any(|b| b.1 == Act::Copie(ids[6])) && !b.iter().any(|b| b.1 == Act::Copie(ids[0])));
        let b = faire("onglet_presse_cherche", Some(P_PRESSE), &|c| c.ilot_style = IlotStyle::Barre, &|i| (i.cherche, i.saisie) = ("RUE".into(), true));
        assert_eq!(b.iter().filter(|b| matches!(b.1, Act::Copie(_))).count(), 1);
        faire("onglet_presse_petit", Some(P_PRESSE), &|c| c.ilot_taille = 100, &|_| {});
        for (nom, style) in [("pilule", IlotStyle::Pilule), ("encoche", IlotStyle::Encoche), ("barre", IlotStyle::Barre)] {
            let b = faire(&format!("image_{nom}"), None, &|c| c.ilot_style = style, &|i| i.image_copiee = Some((Instant::now(), ids[1])));
            assert!(b.iter().any(|b| b.1 == Act::ImageCopiee(ids[1]) && b.0 .1 > 30.0));
        }
        // Beaucoup d'applis : la molette les montre toutes, et le « + » reste atteignable.
        let beaucoup = |c: &mut config::Config| c.ilot_apps = (0..30).map(|n| format!("sys:{}", ["calc", "desktop", "explorer"][n % 3])).collect();
        let b = faire("onglet_applis_plein", Some(P_APPLIS), &beaucoup, &|_| {});
        assert!(b.iter().any(|b| b.1 == Act::App(0)) && !b.iter().any(|b| b.1 == Act::AppAdd));
        let b = faire("onglet_applis_fin", Some(P_APPLIS), &beaucoup, &|i| i.applis_defil = 99);
        assert!(!b.iter().any(|b| b.1 == Act::App(0)) && b.iter().any(|b| b.1 == Act::AppAdd));
        faire("deplace", Some(P_APPLIS), &rien, &|i| i.deplace = Some(Deplace { id: "sys:explorer".into(), pilule: false, x: 470.0, y: 150.0 }));
    }

    #[test]
    fn epingler_une_appli() {
        let mut c = config::Config { ilot_apps: Vec::new(), ..Default::default() };
        let vu = |c: &config::Config| (c.ilot_apps.len(), c.ilot_pilule_gauche.len(), c.ilot_pilule_droite.len());
        changer_epingle(&mut c, "shell:AppsFolder\\Demo", 0);
        assert_eq!(vu(&c), (1, 0, 0));
        changer_epingle(&mut c, "shell:AppsFolder\\Demo", 1);
        assert_eq!(vu(&c), (1, 1, 0));
        // De l'autre côté de l'heure : déplacée, pas doublée. Une deuxième fois : retirée.
        changer_epingle(&mut c, "shell:appsfolder\\demo", 2);
        assert_eq!(vu(&c), (1, 0, 1));
        changer_epingle(&mut c, "shell:AppsFolder\\Demo", 2);
        changer_epingle(&mut c, "shell:AppsFolder\\Demo", 0);
        assert_eq!(vu(&c), (0, 0, 0));
    }

    #[test]
    fn sous_la_barre() {
        let r = |t, b| RECT { left: 10, top: t, right: 500, bottom: b };
        // Déjà dessous ; à moitié cachée ; trop haute pour descendre entière.
        assert_eq!(descendre(&r(30, 400), 30, 1000, true), None);
        assert_eq!(descendre(&r(5, 400), 30, 1000, true), Some(r(30, 425)));
        assert_eq!(descendre(&r(0, 1000), 30, 1000, true), Some(r(30, 1000)));
        // Taille fixe, ou elle dépassait déjà : elle garde sa hauteur.
        assert_eq!(descendre(&r(0, 1000), 30, 1000, false), Some(r(30, 1030)));
        assert_eq!(descendre(&r(-8, 1100), 30, 1000, true), Some(r(30, 1138)));
        // Seulement une barre qui reste en place.
        let c = config::Config { ilot: true, ilot_style: IlotStyle::Barre, ilot_auto: false, ilot_ligne: false, ..Default::default() };
        assert!(garde_sa_place(&c));
        for d in [config::Config { ilot_auto: true, ..c.clone() }, config::Config { ilot_ligne: true, ..c.clone() }, config::Config { ilot_style: IlotStyle::Pilule, ..c.clone() }, config::Config { ilot: false, ..c }] {
            assert!(!garde_sa_place(&d));
        }
    }

    /// Fait vivre un îlot sans fenêtre pendant `ms`.
    fn vivre(i: &mut Island, ms: u64) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(ms) {
            i.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Déplacer les applis épinglées, dans l'onglet et de chaque côté de l'heure :
    /// `cargo test deplacement -- --ignored` (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    #[ignore]
    fn deplacement() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        config::update(|c| {
            *c = config::Config::default();
            c.ilot_pilule_gauche = ids(&["sys:calc"]);
            c.ilot_pilule_droite = ids(&["sys:desktop", "sys:explorer"]);
        });
        let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
        i.clock = "12:00".into();
        i.relayout();
        let poser = |i: &mut Island| {
            let (w, h) = i.target();
            (i.w.x, i.h.x) = (w, h);
            i.draw();
        };
        poser(&mut i);
        let place = |i: &Island, a: Act| i.buttons.iter().find(|b| b.1 == a).map(|b| (b.0 .0 + b.0 .2 / 2.0, b.0 .1 + b.0 .3 / 2.0)).unwrap();
        let cotes = || (config::get().ilot_pilule_gauche.clone(), config::get().ilot_pilule_droite.clone());
        // L'Explorateur passe avant le Bureau, puis à gauche de l'heure, puis tout au bout.
        i.deplace = Some(Deplace { id: "sys:explorer".into(), pilule: true, x: 0.0, y: 0.0 });
        let (x, y) = place(&i, Act::PillApp(1));
        i.deplacer(x - 1.0, y);
        assert_eq!(cotes(), (ids(&["sys:calc"]), ids(&["sys:explorer", "sys:desktop"])));
        let x = place(&i, Act::Ouvrir(P_HEURE)).0;
        i.deplacer(x - 1.0, y);
        assert_eq!(cotes(), (ids(&["sys:calc", "sys:explorer"]), ids(&["sys:desktop"])));
        let stable = cotes();
        i.deplacer(x - 1.0, y); // immobile : rien ne change
        assert_eq!(cotes(), stable);
        i.deplacer(0.0, y);
        assert_eq!(cotes().0, ids(&["sys:explorer", "sys:calc"]));
        // Dans l'onglet Applis : la première va à la place de la troisième.
        (i.page, i.expanded, i.open.x) = (P_APPLIS, true, 100.0);
        poser(&mut i);
        let avant = config::get().ilot_apps.clone();
        i.deplace = Some(Deplace { id: avant[0].clone(), pilule: false, x: 0.0, y: 0.0 });
        let (x, y) = place(&i, Act::App(2));
        i.deplacer(x, y);
        let apres = config::get().ilot_apps.clone();
        assert_eq!((apres[2].clone(), apres.len()), (avant[0].clone(), avant.len()));
        // Un raccourci système retiré d'un ancien fichier de réglages revient.
        assert!(config::APPLIS_SYSTEME.iter().all(|id| apres.iter().any(|a| a == id)));
    }

    unsafe extern "system" fn proc_menu(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, wp, lp)
    }

    /// L'onglet des bureaux qui s'ouvre, image par image, dans une vraie fenêtre (visible 2 s) :
    /// jamais de schéma, l'image en direct dès le début. `cargo test ouverture_directe_reelle -- --ignored`
    #[test]
    #[ignore]
    fn ouverture_directe_reelle() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = config::Config { ilot_couleur: Couleur::Graphite, ilot_opacite: 100, ..Default::default() });
        bureaux::tests::exemples(4, 1);
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let fen = |ex, x, y, w, h| CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x, y, w, h, HWND::default(), HMENU::default(), None, None).unwrap();
            let pomper = |ms: u128| {
                let t = Instant::now();
                while t.elapsed().as_millis() < ms {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
            };
            let (x0, y0) = (900, 500);
            let src = fen(ex, x0 + 20, y0 + 20, 400, 200);
            let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
            i.page = P_BUREAUX;
            i.relayout();
            let (w, h) = (i.canvas.w, i.canvas.h);
            let fond = fen(ex | WS_EX_TOPMOST, x0, y0, w, h);
            pomper(60);
            let peindre = |h: HWND, c: u32| {
                let dc = GetDC(h);
                let b = CreateSolidBrush(COLORREF(c));
                FillRect(dc, &RECT { left: 0, top: 0, right: 3000, bottom: 2000 }, b);
                let _ = DeleteObject(b);
                ReleaseDC(h, dc);
            };
            peindre(fond, 0x00603020);
            peindre(src, 0x0000_FF00);
            i.hwnd = fen(ex | WS_EX_TOPMOST | WS_EX_LAYERED, x0, y0, w, h);
            i.win.0 = x0;
            i.win.1 = y0;
            i.expanded = true;
            i.bureaux_fen = vec![vec![bureaux::Fenetre { hwnd: src.0 as isize, place: [0.1, 0.1, 0.8, 0.8] }]; 4];
            crate::bureaux_vue::preparer_direct(i.hwnd);
            let but = i.expanded_size();
            for (n, e) in [55.0f32, 65.0, 75.0, 90.0, 100.0].into_iter().enumerate() {
                i.open.x = e;
                (i.w.x, i.h.x) = (but.0 * (0.4 + 0.6 * e / 100.0), but.1 * e / 100.0);
                let t = Instant::now();
                i.draw();
                println!("{e} : {:?}", t.elapsed());
                // Aucune icône ni cadre dessiné par l'îlot lui-même.
                assert!(i.fen_icones.is_empty(), "schéma à {e}");
                pomper(60);
                let ecran = GetDC(HWND::default());
                let s = Surface::new(w, h);
                BitBlt(s.dc, 0, 0, w, h, ecran, x0, y0, SRCCOPY).unwrap();
                ReleaseDC(HWND::default(), ecran);
                let mut c = Canvas::new(w, h);
                std::ptr::copy_nonoverlapping(s.bits, c.px.as_mut_ptr(), (w * h) as usize);
                c.px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
                let verts = c.px.iter().filter(|p| { let (r, v, b) = (*p >> 16 & 255, *p >> 8 & 255, *p & 255); v > r + 20 && v > b + 20 }).count();
                assert!(verts > 100, "pas d'image en direct à {e} : {verts}");
                crate::render::enregistrer_calque(&c, &format!("ouv{n}"));
            }
            crate::bureaux_vue::direct_cacher(i.hwnd, true);
            for h in [i.hwnd, fond, src] {
                let _ = DestroyWindow(h);
            }
        }
    }

    /// Le menu clic droit reste devant l'îlot, même après plusieurs rappels « au-dessus » :
    /// `cargo test menu_devant_reel -- --ignored --nocapture` (visible 3 s)
    #[test]
    #[ignore]
    fn menu_devant_reel() {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_menu), hInstance: hinst, lpszClassName: w!("EssaiIlot"), ..Default::default() });
            let avant = GetForegroundWindow();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, w!("EssaiIlot"), w!(""), WS_POPUP | WS_VISIBLE, 300, 300, 400, 200, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let menu = CreatePopupMenu().unwrap();
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Essai"));
            let _ = SetForegroundWindow(h);
            let brut = h.0 as isize;
            let temoin = std::thread::spawn(move || {
                let h = HWND(brut as *mut _);
                std::thread::sleep(Duration::from_millis(500));
                let devant = || {
                    let m = FindWindowW(w!("#32768"), windows::core::PCWSTR::null()).unwrap_or_default();
                    let mut r = RECT::default();
                    let _ = GetWindowRect(m, &mut r);
                    WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }) == m
                };
                let ouvert = extras::menu_ouvert();
                let avant = devant();
                for _ in 0..3 {
                    if !extras::menu_ouvert() {
                        let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                let apres = devant();
                let _ = PostMessageW(h, WM_CANCELMODE, WPARAM(0), LPARAM(0));
                (ouvert, avant, apres)
            });
            let _ = TrackPopupMenu(menu, TPM_RETURNCMD, 350, 350, 0, h, None);
            let r = temoin.join().unwrap();
            let ferme = !extras::menu_ouvert();
            let _ = DestroyMenu(menu);
            let _ = DestroyWindow(h);
            crate::dock::activate(avant);
            println!("menu vu, devant avant, devant après : {r:?} ; plus de menu ensuite : {ferme}");
            assert_eq!((r, ferme), ((true, true, true), true));
        }
    }

    /// Fine ligne et rangement automatique, aller et retour : `cargo test rangement -- --ignored`
    /// (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    #[ignore]
    fn rangement() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        for style in [IlotStyle::Pilule, IlotStyle::Encoche, IlotStyle::Barre] {
            config::update(|c| *c = config::Config { ilot_style: style, ilot_ligne: true, ..Default::default() });
            let mut i = Island::nouveau(HWND::default(), &ecrans::tous()[0].cle);
            i.relayout();
            vivre(&mut i, 2200);
            assert!(i.line, "{style:?} : doit être une ligne");
            assert!(i.h.x < 10.0 * i.k);
            // Un signal la rouvre, puis elle se referme.
            i.vol_flash = Some(Instant::now());
            i.signaler(300);
            vivre(&mut i, 250);
            assert!(!i.line);
            vivre(&mut i, 2600);
            assert!(i.line);
            // Option décochée : il revient tout seul.
            config::update(|c| c.ilot_ligne = false);
            vivre(&mut i, 100);
            assert!(!i.line);

            config::update(|c| (c.ilot_auto, c.ilot_auto_max) = (true, true));
            vivre(&mut i, 1000);
            assert_eq!(i.rentre, 0.0, "rien de maximisé");
            i.maximisee = true;
            vivre(&mut i, 1000);
            assert_eq!(i.rentre, 1.0);
            // La bande du bord reste là pour la souris, et rien d'autre ne se voit.
            assert!(i.canvas.px.iter().any(|p| p >> 24 != 0) && i.canvas.px.iter().all(|p| p >> 24 <= 2));
            (i.hover, i.left_at) = (true, None);
            vivre(&mut i, 800);
            assert_eq!(i.rentre, 0.0);
        }
    }

    /// Un vrai îlot, ouvert puis refermé par ses raccourcis (visible 2 s) :
    /// `cargo test ouvrir_reel -- --ignored` (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    #[ignore]
    fn ouvrir_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = config::Config::default());
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        assert!(!ouvrir(None, true), "pas encore d'îlot");
        create(&ecrans::tous()[0].cle);
        let h = ilots()[0];
        let _p = pour(h);
        let etat = || with(|i| (i.expanded, i.page)).unwrap();
        let attendre = |ms: u64| {
            let t = Instant::now();
            let mut m = MSG::default();
            while t.elapsed() < Duration::from_millis(ms) {
                unsafe {
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert!(ouvrir(Some(P_PRESSE), true));
        attendre(700);
        assert_eq!(etat(), (true, P_PRESSE));
        // Un autre raccourci change de page, sans refermer ; le même referme.
        assert!(ouvrir(Some(P_NOTIFS), true));
        assert_eq!(etat(), (true, P_NOTIFS));
        assert!(ouvrir(None, true));
        attendre(500);
        assert_eq!(etat(), (false, P_NOTIFS));
        // Caché par une appli en plein écran : il se montre quand même.
        with(|i| i.hidden = true);
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
            assert!(ouvrir(None, true) && IsWindowVisible(h).as_bool());
        }
        // Page désactivée.
        config::update(|c| c.ilot_presse = false);
        assert!(!ouvrir(Some(P_PRESSE), true));
        unsafe {
            let _ = DestroyWindow(h);
        }
    }

    /// Copier, voir l'image sous l'îlot, ouvrir l'historique, chercher et valider, avec de vrais
    /// messages, dans une station Windows à part : `cargo test presse_reel -- --ignored`
    #[test]
    #[ignore]
    fn presse_reel() {
        std::thread::spawn(|| unsafe {
            copies::tests::station_a_part();
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            config::update(|c| *c = config::Config::default());
            let cle = ecrans::tous()[0].cle.clone();
            create(&cle);
            let h = ilots()[0];
            let _p = pour(h);
            let attendre = |quoi: &str, f: &dyn Fn(&mut Island) -> bool| {
                let t = Instant::now();
                let mut m = MSG::default();
                while with(f) != Some(true) {
                    assert!(t.elapsed().as_secs() < 15, "{quoi}"); // (sans optimisation, le dessin est lent)
                    while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            with(|i| {
                i.chef = true;
                i.update_clip_listener();
            });
            let autre = CreateWindowExW(WS_EX_LEFT, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            copies::tests::copier_ailleurs(autre, false, "un mot à retrouver");
            attendre("texte vu", &|i| i.clip_flash.is_some() && i.copies_visibles().len() == 1);
            let base = with(|i| i.canvas.h).unwrap();
            copies::tests::copier_ailleurs(autre, true, "");
            attendre("image sous l'îlot", &|i| i.buttons.iter().any(|b| matches!(b.1, Act::ImageCopiee(_))) && i.langue_h.x > 40.0);
            let clic = |act: &dyn Fn(Act) -> bool, touches: usize| {
                let r = with(|i| i.buttons.iter().find(|b| act(b.1)).unwrap().0).unwrap();
                let p = LPARAM(((r.1 + r.3 / 2.0) as isize) << 16 | (r.0 + 12.0) as isize);
                SendMessageW(h, WM_LBUTTONDOWN, WPARAM(1 | touches), p);
                SendMessageW(h, WM_LBUTTONUP, WPARAM(touches), p);
            };
            clic(&|a| matches!(a, Act::ImageCopiee(_)), 0);
            with(|i| i.hold_open(60)); // comme si la souris restait dessus
            attendre("historique ouvert", &|i| i.expanded && i.page == P_PRESSE && i.buttons.iter().filter(|b| matches!(b.1, Act::Copie(_))).count() == 2);
            assert!(with(|i| i.canvas.h).unwrap() > base);
            // La recherche au clavier.
            clic(&|a| a == Act::CopieChercher, 0);
            println!("clavier pris : {:?}", with(|i| i.saisie));
            with(|i| i.saisie = true);
            let touche = |vk: VIRTUAL_KEY| SendMessageW(h, WM_KEYDOWN, WPARAM(vk.0 as usize), LPARAM(0));
            for c in "MOT x".encode_utf16() {
                SendMessageW(h, WM_CHAR, WPARAM(c as usize), LPARAM(0));
            }
            assert_eq!(with(|i| (i.cherche.clone(), i.copies_visibles().len())), Some(("MOT x".into(), 0)));
            touche(VK_RETURN); // rien à valider : rien ne se passe
            SendMessageW(h, WM_CHAR, WPARAM(8), LPARAM(0));
            assert_eq!(with(|i| i.copies_visibles().len()), Some(1));
            touche(VK_ESCAPE);
            assert_eq!(with(|i| (i.cherche.is_empty(), i.expanded)), Some((true, true)));
            touche(VK_DOWN);
            touche(VK_DOWN);
            assert_eq!(with(|i| i.presse_choix), Some(1), "la dernière");
            touche(VK_TAB);
            assert_eq!(with(|i| (i.filtre, i.copies_visibles().len())), Some((Filtre::Textes, 1)));
            touche(VK_RETURN);
            assert_eq!(extras::clipboard_text(h).as_deref(), Some("un mot à retrouver"));
            attendre("refermé, à sa taille", &|i| !i.expanded && !i.saisie && i.canvas.h == base);
            assert!(with(|i| i.coller.is_none()).unwrap(), "pas dans une fenêtre à nous");
            // La nôtre n'est pas recomptée, et passe en tête.
            assert!(matches!(copies::liste(Filtre::Tout, "").iter().map(|c| &c.contenu).collect::<Vec<_>>()[..], [Contenu::Texte(_), Contenu::Image(..)]));
            // Épingler et retirer, au clavier.
            with(|i| {
                i.perform(Act::Ouvrir(P_PRESSE));
                i.hold_open(60);
            });
            attendre("rouvert", &|i| i.open.x > 95.0);
            with(|i| i.saisie = true);
            touche(VK_DOWN);
            let image = with(|i| i.copies_visibles()[1].id).unwrap();
            SendMessageW(h, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0)); // hors de tout bouton : sans effet sur la liste
            copies::epingler(image);
            assert_eq!(copies::liste(Filtre::Tout, "")[0].id, image, "les épinglées d'abord");
            with(|i| (i.expanded, i.saisie, i.presse_choix) = (true, true, 1));
            touche(VK_DELETE);
            assert_eq!(copies::liste(Filtre::Tout, "").iter().map(|c| c.id).collect::<Vec<_>>(), [image]);
            // Désactivé : plus rien en mémoire.
            config::update(|c| c.ilot_presse = false);
            with(|i| i.update_clip_listener());
            attendre("oublié", &|i| i.copies_visibles().is_empty());
            let _ = DestroyWindow(h);
        })
        .join()
        .unwrap();
    }

    /// Ce que Ferrisdesk pense de chaque écran : `cargo test plein_ecran_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn plein_ecran_reel() {
        for _ in 0..std::env::var("TOURS").ok().and_then(|t| t.parse().ok()).unwrap_or(1) {
            println!("{:?}", ecrans::tous().iter().map(|e| (fullscreen_app(&e.rect), crate::dock::fenetre_maximisee(e.hmon))).collect::<Vec<_>>());
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}
