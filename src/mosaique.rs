//! Le mode Mosaïque : les fenêtres se partagent l'écran toutes seules, sans se recouvrir, et
//! glissent à leur place. Désactivé d'origine.
//!
//! Une fenêtre qui s'ouvre prend la moitié de la place de celle qui est active (arbre.rs). On
//! peut en tirer une par son titre pour la poser ailleurs, tirer un bord pour changer le
//! partage, ou tout faire au clavier (raccourcis.rs).
//!
//! Tout se passe dans un fil à part, au rythme de l'écran : ni le dock ni l'îlot n'attendent.
//! Windows garde la main sur l'affichage : on ne fait que déplacer les fenêtres, et on les
//! remet où elles étaient quand le mode s'arrête.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::arbre::{courbe, voisine, Arbre, Dir, Zone};
use crate::config::{self, Config, DockCote, IlotStyle};
use crate::{dock, ecrans, journal, reglages};

/// Ce qu'on peut demander au clavier.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ordre {
    /// Passer à la fenêtre voisine.
    Aller(Dir),
    /// Échanger de place avec elle.
    Deplacer(Dir),
    /// Tout l'espace pour la fenêtre active, ou retour à sa place.
    Agrandir,
    /// Côte à côte, ou l'une sur l'autre.
    Tourner,
    /// Hors de la mosaïque, ou dedans.
    Liberer,
}

const ORDRES: [Ordre; 11] = [
    Ordre::Aller(Dir::Gauche),
    Ordre::Aller(Dir::Droite),
    Ordre::Aller(Dir::Haut),
    Ordre::Aller(Dir::Bas),
    Ordre::Deplacer(Dir::Gauche),
    Ordre::Deplacer(Dir::Droite),
    Ordre::Deplacer(Dir::Haut),
    Ordre::Deplacer(Dir::Bas),
    Ordre::Agrandir,
    Ordre::Tourner,
    Ordre::Liberer,
];

// Messages au fil de la mosaïque.
const WM_ORDRE: u32 = WM_APP + 1;
const WM_REGLAGES: u32 = WM_APP + 2;

/// Un écran, et un bureau virtuel de Windows.
type Lieu = (String, u128);

/// Les réglages veulent-ils une mosaïque ici ?
fn admis(l: &Lieu, c: &Config) -> bool {
    !c.mosaique_sans_ecrans.contains(&l.0) && (c.mosaique_sans_bureaux.is_empty() || !c.mosaique_sans_bureaux.contains(&crate::bureaux::cle(l.1)))
}

/// Une fenêtre rangée.
struct Suivie {
    lieu: Lieu,
    /// Où elle était avant qu'on y touche.
    origine: WINDOWPLACEMENT,
    /// Sa place dans la mosaïque.
    but: Zone,
    /// Ouverte ou remontée à l'instant, et rangée sur l'écran qu'on a choisi : l'appli peut encore vouloir
    /// retourner où elle était la dernière fois.
    amenee: Option<Instant>,
    /// Combien de fois elle n'est pas restée à sa place.
    essais: u32,
    dernier_essai: Instant,
    /// Le cadre invisible de Windows autour d'elle : gauche, haut, droite, bas.
    cadre: [f32; 4],
}

struct Anim {
    de: Zone,
    depuis: Instant,
    /// Le dernier rectangle demandé, et depuis combien d'images elle ne l'a pas atteint.
    demande: Option<RECT>,
    retard: u32,
}

/// La souris déplace ou étire une fenêtre.
struct Geste {
    h: isize,
    depart: RECT,
    etire: bool,
}

struct Etat {
    arbres: HashMap<Lieu, Arbre>,
    suivies: HashMap<isize, Suivie>,
    /// Laissées tranquilles : libérées au clavier, ou qui refusent d'être rangées.
    libres: HashSet<isize>,
    /// Toutes les fenêtres d'applis déjà vues, sur tous les bureaux : les autres viennent de s'ouvrir.
    connues: HashSet<isize>,
    /// L'écran des fenêtres réduites ou cachées, et depuis quand celles-ci le sont : certaines
    /// applis (Steam) reviennent où elles veulent.
    parties: HashMap<isize, (String, Option<Instant>)>,
    active: isize,
    /// La fenêtre qui a tout l'espace.
    grande: Option<isize>,
    anims: HashMap<isize, Anim>,
    geste: Option<Geste>,
    ecrans: Vec<ecrans::Ecran>,
    bureaux: Option<IVirtualDesktopManager>,
    /// Montre où la fenêtre tirée va se poser.
    apercu: HWND,
    apercu_ici: Option<Zone>,
    apercu_but: Option<Zone>,
    /// Quand relire la liste des fenêtres, et vérifier qu'elles sont à leur place.
    relire: Option<Instant>,
    verifier: Option<Instant>,
    /// La couleur de bord a été changée.
    bordee: isize,
}

static FIL: AtomicU32 = AtomicU32::new(0);
/// Prévient quand le fil a fini de tout remettre.
static FIN: Mutex<Option<Receiver<()>>> = Mutex::new(None);
/// Les applis rangées en ce moment (nom du .exe), pour les réglages.
static APPLIS: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    static EVENEMENTS: RefCell<VecDeque<(u32, isize)>> = const { RefCell::new(VecDeque::new()) };
}

pub fn applis() -> Vec<String> {
    APPLIS.lock().map(|a| a.clone()).unwrap_or_default()
}

/// Suit les réglages : démarre, s'arrête, ou se range autrement.
pub fn config_changed() {
    let fil = FIL.load(Ordering::Relaxed);
    match (config::get().mosaique, fil) {
        (true, 0) => demarrer(),
        (false, f) if f != 0 => arreter(),
        (true, f) => unsafe {
            let _ = PostThreadMessageW(f, WM_REGLAGES, WPARAM(0), LPARAM(0));
        },
        _ => {}
    }
}

pub fn demander(o: Ordre) {
    let i = ORDRES.iter().position(|x| *x == o).unwrap_or(0);
    let fil = FIL.load(Ordering::Relaxed);
    if fil != 0 {
        unsafe {
            let _ = PostThreadMessageW(fil, WM_ORDRE, WPARAM(i), LPARAM(0));
        }
    }
}

fn demarrer() {
    let (pret, prete) = channel();
    let (fini, finie) = channel();
    std::thread::spawn(move || {
        unsafe {
            // Crée la file de messages avant de donner notre numéro.
            let mut m = MSG::default();
            let _ = PeekMessageW(&mut m, HWND::default(), 0, 0, PM_NOREMOVE);
            FIL.store(GetCurrentThreadId(), Ordering::Relaxed);
            let _ = pret.send(());
            tourner();
        }
        FIL.store(0, Ordering::Relaxed);
        let _ = fini.send(());
    });
    let _ = prete.recv_timeout(Duration::from_secs(1));
    if let Ok(mut f) = FIN.lock() {
        *f = Some(finie);
    }
}

/// Arrête le mode, et attend que les fenêtres soient remises (un instant au plus).
pub fn arreter() {
    let fil = FIL.load(Ordering::Relaxed);
    if fil == 0 {
        return;
    }
    unsafe {
        let _ = PostThreadMessageW(fil, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    if let Some(f) = FIN.lock().ok().and_then(|mut f| f.take()) {
        let _ = f.recv_timeout(Duration::from_millis(1500));
    }
}

// ---------------------------------------------------------------------------
// Lire et déplacer les fenêtres des autres applis

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

fn rect(h: isize) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd(h), &mut r);
    }
    r
}

fn zone(r: &RECT) -> Zone {
    Zone { x: r.left as f32, y: r.top as f32, w: (r.right - r.left) as f32, h: (r.bottom - r.top) as f32 }
}

/// Windows entoure les fenêtres d'un cadre invisible (pour les étirer) : sans le compter,
/// l'écart entre elles serait faux.
fn cadre(h: isize) -> [f32; 4] {
    let (r, mut v) = (rect(h), RECT::default());
    let lu = unsafe { DwmGetWindowAttribute(hwnd(h), DWMWA_EXTENDED_FRAME_BOUNDS, &mut v as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32) }.is_ok();
    let c = [v.left - r.left, v.top - r.top, r.right - v.right, r.bottom - v.bottom];
    if lu && v.right > v.left && c.iter().all(|x| (0..=40).contains(x)) {
        c.map(|x| x as f32)
    } else {
        [0.0; 4]
    }
}

/// Le rectangle à demander à Windows pour que la fenêtre se voie dans cette zone.
fn avec_cadre(z: &Zone, c: &[f32; 4]) -> RECT {
    RECT { left: (z.x - c[0]).round() as i32, top: (z.y - c[1]).round() as i32, right: (z.x + z.w + c[2]).round() as i32, bottom: (z.y + z.h + c[3]).round() as i32 }
}

fn sans_cadre(r: &RECT, c: &[f32; 4]) -> Zone {
    let z = zone(r);
    Zone { x: z.x + c[0], y: z.y + c[1], w: z.w - c[0] - c[2], h: z.h - c[1] - c[3] }
}

fn poser(h: isize, r: &RECT) -> bool {
    // ASYNC : une appli occupée ne nous fait pas attendre.
    let f = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe { SetWindowPos(hwnd(h), HWND::default(), r.left, r.top, r.right - r.left, r.bottom - r.top, f) }.is_ok()
}

fn remettre(h: isize, origine: &WINDOWPLACEMENT) {
    unsafe {
        if !IsWindow(hwnd(h)).as_bool() || IsIconic(hwnd(h)).as_bool() {
            return;
        }
        // Sans changer la fenêtre active.
        let montrer = if origine.showCmd == SW_SHOWMAXIMIZED.0 as u32 { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE };
        let _ = SetWindowPlacement(hwnd(h), &WINDOWPLACEMENT { flags: WPF_ASYNCWINDOWPLACEMENT, showCmd: montrer.0 as u32, ..*origine });
    }
}

fn cachee_par_windows(h: isize) -> bool {
    let mut c = 0u32;
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd(h), DWMWA_CLOAKED, &mut c as *mut _ as *mut c_void, 4);
    }
    c != 0
}

fn agrandie(h: isize) -> bool {
    unsafe { IsZoomed(hwnd(h)).as_bool() }
}

/// Vidéo ou jeu en plein écran : on n'y touche pas.
fn plein_ecran(h: isize) -> bool {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST), &mut mi);
        let (r, m) = (rect(h), mi.rcMonitor);
        !agrandie(h) && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Le nom du programme d'une fenêtre, en minuscules.
pub(crate) fn programme(h: isize) -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd(h), Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut b = [0u16; 512];
        let mut n = b.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(b.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        let t = String::from_utf16_lossy(&b[..if ok { n as usize } else { 0 }]);
        t.rsplit('\\').next().unwrap_or("").to_lowercase()
    }
}

/// Une fenêtre d'appli qu'on peut ranger : avec un titre, étirable, et pas à nous. Les boîtes
/// de dialogue et les petites fenêtres fixes restent libres.
fn rangeable(h: isize, c: &Config) -> bool {
    unsafe {
        let (s, ex) = (GetWindowLongW(hwnd(h), GWL_STYLE) as u32, GetWindowLongW(hwnd(h), GWL_EXSTYLE) as u32);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd(h), Some(&mut pid));
        s & WS_THICKFRAME.0 != 0
            && s & WS_CAPTION.0 == WS_CAPTION.0
            && ex & WS_EX_TOPMOST.0 == 0
            && !IsIconic(hwnd(h)).as_bool()
            && (cfg!(test) || pid != std::process::id())
            && !plein_ecran(h)
            && !c.mosaique_exclues.contains(&programme(h))
    }
}

fn bord(h: isize, couleur: Option<[u8; 3]>) {
    const ORIGINE: u32 = 0xFFFF_FFFF; // DWMWA_COLOR_DEFAULT
    let v = couleur.map_or(ORIGINE, |c| (c[2] as u32) << 16 | (c[1] as u32) << 8 | c[0] as u32);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd(h), DWMWA_BORDER_COLOR, &v as *const _ as *const c_void, 4);
    }
}

/// Windows demande des fenêtres sans animation (réglage d'accessibilité).
fn sans_animation() -> bool {
    let mut oui = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut oui as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    !oui.as_bool()
}

/// L'espace à partager sur un écran : sans la barre des tâches, le dock ni l'îlot, sauf quand
/// ils se cachent d'eux-mêmes.
fn espace(e: &ecrans::Ecran, c: &Config) -> (Zone, f32) {
    let ecart = c.mosaique_ecart as f32 * e.echelle;
    let mut t = e.travail;
    let mut haut = e.rect.top;
    if c.dock && (c.dock_tous_ecrans || e.principal) && (!c.dock_auto || c.dock_auto_max) {
        let n = (e.echelle * (c.dock_taille as f32 * 1.32 + 8.0)) as i32;
        // À la place de la barre des tâches, il est au bord de l'écran (et Windows lui a
        // peut-être déjà réservé sa place) ; sinon il est à côté d'elle.
        let b = if c.dock_barre { e.rect } else { e.travail };
        match c.dock_cote {
            DockCote::Bas => t.bottom = t.bottom.min(b.bottom - n),
            DockCote::Haut => {
                // (La place de travail peut déjà être sous la barre de l'îlot, plus bas que lui.)
                haut = if crate::ilot::garde_sa_place(c) { e.rect.top } else { b.top } + n;
                t.top = t.top.max(haut);
            }
            DockCote::Gauche => t.left = t.left.max(b.left + n),
            DockCote::Droite => t.right = t.right.min(b.right - n),
        }
    }
    if c.ilot && (c.ilot_tous_ecrans || e.principal) && (!c.ilot_auto || c.ilot_auto_max) && !c.ilot_ligne {
        let h = match c.ilot_style {
            IlotStyle::Pilule => 40.0,
            IlotStyle::Encoche => 32.0,
            IlotStyle::Barre => 30.0,
        };
        t.top = t.top.max(haut + (e.echelle * c.ilot_taille as f32 / 100.0 * h) as i32);
    }
    let z = zone(&t);
    (Zone { x: z.x + ecart, y: z.y + ecart, w: z.w - 2.0 * ecart, h: z.h - 2.0 * ecart }, ecart)
}

// ---------------------------------------------------------------------------
// Le fil

unsafe extern "system" fn evenement(_: HWINEVENTHOOK, ev: u32, h: HWND, objet: i32, enfant: i32, _: u32, _: u32) {
    // (Seulement les fenêtres elles-mêmes : ni leurs boutons, ni le curseur.)
    if objet == 0 && enfant == 0 && !h.is_invalid() {
        EVENEMENTS.with(|e| {
            let mut e = e.borrow_mut();
            if e.back() != Some(&(ev, h.0 as isize)) {
                e.push_back((ev, h.0 as isize));
            }
        });
    }
}

unsafe fn tourner() {
    let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
    let mut e = Etat::nouveau();
    let hors_contexte = if cfg!(test) { 0 } else { 2 }; // WINEVENT_SKIPOWNPROCESS
    let crochets: Vec<HWINEVENTHOOK> = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ]
    .into_iter()
    .map(|(a, b)| SetWinEventHook(a, b, None, Some(evenement), 0, 0, hors_contexte))
    .collect();
    e.premiere_fois();
    journal::log(&format!("Mosaïque : {} fenêtre(s) rangée(s)", e.suivies.len()));
    let mut m = MSG::default();
    'fil: loop {
        // Rien à animer : on dort jusqu'au prochain message ou rendez-vous.
        if e.anims.is_empty() && !e.apercu_bouge() {
            let attente = [e.relire, e.verifier].into_iter().flatten().map(|t| t.saturating_duration_since(Instant::now()).as_millis() as u32).min().unwrap_or(INFINITE);
            MsgWaitForMultipleObjects(None, false, attente, QS_ALLINPUT);
        }
        while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
            match m.message {
                WM_QUIT => break 'fil,
                WM_ORDRE if m.hwnd.is_invalid() => e.ordre(ORDRES[m.wParam.0.min(ORDRES.len() - 1)]),
                WM_REGLAGES if m.hwnd.is_invalid() => e.reglages(),
                _ => {
                    DispatchMessageW(&m);
                }
            }
        }
        while let Some((ev, h)) = EVENEMENTS.with(|e| e.borrow_mut().pop_front()) {
            e.evenement(ev, h);
        }
        let ici = Instant::now();
        if e.relire.is_some_and(|t| t <= ici) {
            e.relire = None;
            e.synchroniser();
        }
        if e.verifier.is_some_and(|t| t <= ici) {
            e.verifier = None;
            e.verifier_places();
        }
        if !e.anims.is_empty() || e.apercu_bouge() {
            e.avancer();
            // La prochaine image de l'écran.
            if DwmFlush().is_err() {
                std::thread::sleep(Duration::from_millis(8));
            }
        }
    }
    for c in crochets {
        let _ = UnhookWinEvent(c);
    }
    let n = e.suivies.len();
    e.tout_remettre();
    journal::log(&format!("Mosaïque arrêtée : {n} fenêtre(s) remise(s) à leur place"));
    drop(e);
    if com {
        CoUninitialize();
    }
}

impl Etat {
    fn nouveau() -> Self {
        Self {
            arbres: HashMap::new(),
            suivies: HashMap::new(),
            libres: HashSet::new(),
            connues: HashSet::new(),
            parties: HashMap::new(),
            active: 0,
            grande: None,
            anims: HashMap::new(),
            geste: None,
            ecrans: ecrans::tous(),
            bureaux: unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER).ok() },
            apercu: creer_apercu(),
            apercu_ici: None,
            apercu_but: None,
            relire: None,
            verifier: None,
            bordee: 0,
        }
    }

    /// Range les fenêtres déjà ouvertes, de gauche à droite comme elles sont.
    fn premiere_fois(&mut self) {
        let c = config::get();
        let mut l: Vec<isize> = dock::app_windows().into_iter().map(|h| h.0 as isize).filter(|h| rangeable(*h, &c)).collect();
        l.sort_by_key(|h| (rect(*h).left, rect(*h).top));
        for h in l {
            self.adopter(h, None);
        }
        self.noter();
        self.devenir_active(unsafe { GetForegroundWindow() }.0 as isize);
        self.arranger(false);
    }

    fn lieu(&self, h: isize) -> Option<Lieu> {
        let m = ecrans::de_fenetre(hwnd(h));
        let e = self.ecrans.iter().find(|e| e.hmon == m)?;
        // Chaque bureau virtuel de Windows a sa mosaïque.
        let b = self.bureaux.as_ref().and_then(|b| unsafe { b.GetWindowDesktopId(hwnd(h)).ok() }).map_or(0, |g| g.to_u128());
        Some((e.cle.clone(), b))
    }

    /// Sur l'écran de la souris, si ce n'est pas déjà le sien.
    fn lieu_souris(&self, h: isize) -> Option<Lieu> {
        let (x, y) = souris();
        let dedans = |r: &RECT| (r.left as f32) <= x && x < r.right as f32 && (r.top as f32) <= y && y < r.bottom as f32;
        let e = self.ecrans.iter().find(|e| dedans(&e.rect))?;
        let l = self.lieu(h)?;
        (l.0 != e.cle).then(|| (e.cle.clone(), l.1))
    }

    /// Retient les fenêtres ouvertes. Une fenêtre cachée sur ce bureau-ci n'est pas encore
    /// ouverte (les applis du Store préparent la leur à l'avance).
    fn noter(&mut self) {
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
            if dock::fenetre_appli(h) {
                (*(lp.0 as *mut Vec<isize>)).push(h.0 as isize);
            }
            TRUE
        }
        let mut toutes: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut toutes as *mut _ as isize));
        }
        let ailleurs = |h: isize| self.bureaux.as_ref().is_some_and(|b| unsafe { b.IsWindowOnCurrentVirtualDesktop(hwnd(h)) }.is_ok_and(|ici| !ici.as_bool()));
        toutes.retain(|h| !cachee_par_windows(*h) || ailleurs(*h));
        // (Celles qui n'existent plus s'oublient : Windows réutilise leurs numéros.)
        self.connues.retain(|h| unsafe { IsWindow(hwnd(*h)).as_bool() });
        self.parties.retain(|h, _| unsafe { IsWindow(hwnd(*h)).as_bool() });
        for h in &toutes {
            // Déjà réduite quand on l'a trouvée : Windows sait encore sur quel écran elle était.
            if unsafe { IsIconic(hwnd(*h)).as_bool() } && !self.parties.contains_key(h) {
                if let Some(l) = self.lieu(*h) {
                    self.parties.insert(*h, (l.0, None));
                }
            }
        }
        self.connues.extend(toutes);
    }

    /// Où ranger une fenêtre qui apparaît, si ce n'est pas là où elle est. Réduite puis remontée :
    /// sur l'écran qu'elle avait. Neuve, ou rouverte après avoir été fermée dans la zone de
    /// notification : là où est la souris.
    fn accueil(&mut self, h: isize, souris: bool) -> Option<Lieu> {
        let partie = self.parties.remove(&h);
        let rouverte = partie.as_ref().is_some_and(|p| p.1.is_some_and(|t| t.elapsed().as_secs() >= 1));
        if self.geste.is_some() {
            return None;
        }
        if rouverte || !self.connues.contains(&h) {
            return if souris { self.lieu_souris(h) } else { None };
        }
        let (cle, _) = partie?;
        self.ecrans.iter().any(|e| e.cle == cle).then_some(())?;
        Some((cle, self.lieu(h)?.1))
    }

    fn espace(&self, l: &Lieu, c: &Config) -> Option<(Zone, f32)> {
        self.ecrans.iter().find(|e| e.cle == l.0).map(|e| espace(e, c))
    }

    fn adopter(&mut self, h: isize, lieu: Option<Lieu>) {
        let c = config::get();
        let Some(lieu) = lieu.or_else(|| self.lieu(h)).filter(|l| admis(l, &c)) else { return };
        let Some((z, ecart)) = self.espace(&lieu, &c) else { return };
        let mut origine = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            let _ = GetWindowPlacement(hwnd(h), &mut origine);
            if agrandie(h) {
                // Sans l'activer.
                let p = WINDOWPLACEMENT { showCmd: SW_SHOWNOACTIVATE.0 as u32, flags: WPF_ASYNCWINDOWPLACEMENT, ..origine };
                let _ = SetWindowPlacement(hwnd(h), &p);
            }
        }
        let a = self.arbres.entry(lieu.clone()).or_default();
        a.inserer(h, Some(self.active), None, z, ecart);
        if !self.suivies.contains_key(&self.active) {
            self.active = h;
        }
        self.suivies.insert(h, Suivie { lieu, origine, but: Zone::default(), amenee: None, essais: 0, dernier_essai: Instant::now(), cadre: [0.0; 4] });
    }

    fn oublier(&mut self, h: isize) {
        if let Some(s) = self.suivies.remove(&h) {
            if let Some(a) = self.arbres.get_mut(&s.lieu) {
                a.retirer(h);
            }
            self.arbres.retain(|_, a| !a.vide());
        }
        self.anims.remove(&h);
        if self.grande == Some(h) {
            self.grande = None;
        }
        if self.geste.as_ref().is_some_and(|g| g.h == h) {
            self.finir_geste();
        }
        if self.bordee == h {
            bord(h, None);
            self.bordee = 0;
        }
    }

    /// Relit la liste des fenêtres : les nouvelles sont rangées, les parties laissent la place.
    fn synchroniser(&mut self) {
        let c = config::get();
        let sur_un_autre_bureau = |h: isize| self.bureaux.as_ref().is_some_and(|b| unsafe { b.IsWindowOnCurrentVirtualDesktop(hwnd(h)) }.is_ok_and(|ici| !ici.as_bool()));
        let visibles: Vec<isize> = dock::app_windows().into_iter().map(|h| h.0 as isize).collect();
        let parties: Vec<isize> = self
            .suivies
            .keys()
            .copied()
            .filter(|h| unsafe {
                // Cachée par Windows : sur un autre bureau virtuel, sa place l'attend. Sinon, c'est
                // une appli du Store qu'on a fermée.
                !IsWindow(hwnd(*h)).as_bool()
                    || IsIconic(hwnd(*h)).as_bool()
                    || !IsWindowVisible(hwnd(*h)).as_bool()
                    || (cachee_par_windows(*h) && !sur_un_autre_bureau(*h))
                    || (!c.mosaique_exclues.is_empty() && c.mosaique_exclues.contains(&programme(*h)))
            })
            .collect();
        let change = !parties.is_empty();
        for h in parties {
            if let Some(s) = self.suivies.get(&h).filter(|_| unsafe { IsWindow(hwnd(h)).as_bool() }) {
                let cachee = unsafe { !IsWindowVisible(hwnd(h)).as_bool() };
                self.parties.insert(h, (s.lieu.0.clone(), cachee.then(Instant::now)));
            }
            self.oublier(h);
        }
        self.libres.retain(|h| unsafe { IsWindow(hwnd(*h)).as_bool() });
        // Envoyée sur un autre bureau virtuel.
        let deplacees: Vec<isize> = self.suivies.iter().filter(|(h, s)| self.lieu(**h).is_some_and(|l| l.1 != s.lieu.1)).map(|x| *x.0).collect();
        deplacees.into_iter().for_each(|h| self.demenager(h));
        let neuves: Vec<isize> = visibles.into_iter().filter(|h| !self.suivies.contains_key(h) && !self.libres.contains(h) && rangeable(*h, &c)).collect();
        for h in &neuves {
            // (Vers un écran sans mosaïque, on n'amène rien : elle reste où l'appli l'a mise.)
            let ici = self.accueil(*h, c.mosaique_souris).filter(|l| admis(l, &c));
            let amenee = ici.is_some();
            self.adopter(*h, ici);
            if let Some(s) = self.suivies.get_mut(h).filter(|_| amenee) {
                s.amenee = Some(Instant::now());
            }
        }
        self.noter();
        if change || neuves.iter().any(|h| self.suivies.contains_key(h)) {
            self.grande = None;
        }
        self.arranger(true);
        // Celle qui vient de s'ouvrir est souvent déjà devant.
        self.devenir_active(unsafe { GetForegroundWindow() }.0 as isize);
    }

    /// Donne sa place à chaque fenêtre. `surgir` : les nouvelles grandissent depuis leur milieu.
    fn arranger(&mut self, surgir: bool) {
        let c = config::get();
        let mut places = Vec::new();
        for (l, a) in &self.arbres {
            let Some((z, ecart)) = self.espace(l, &c) else { continue };
            places.extend(a.placer(z, ecart).into_iter().map(|(h, p)| (h, if self.grande == Some(h) { z } else { p })));
        }
        let mut noms: Vec<String> = Vec::new();
        for (h, z) in places {
            if cachee_par_windows(h) {
                continue; // sur un autre bureau virtuel
            }
            noms.push(programme(h));
            self.viser(h, z, surgir);
        }
        noms.sort();
        noms.dedup();
        if let Ok(mut a) = APPLIS.lock() {
            *a = noms;
        }
    }

    fn viser(&mut self, h: isize, but: Zone, surgir: bool) {
        let Some(s) = self.suivies.get_mut(&h) else { return };
        let neuve = s.but == Zone::default();
        if !neuve && s.but == but && self.anims.contains_key(&h) {
            return; // déjà en route
        }
        if s.but != but {
            (s.but, s.essais) = (but, 0);
        }
        // On n'enlève pas une fenêtre des mains, et le plein écran reste plein.
        if self.geste.as_ref().is_some_and(|g| g.h == h && !g.etire) || (!neuve && agrandie(h)) || plein_ecran(h) {
            return;
        }
        s.cadre = cadre(h);
        let ici = sans_cadre(&rect(h), &s.cadre);
        if !neuve && proche(&ici, &but) {
            self.anims.remove(&h);
            return;
        }
        let de = if neuve && surgir { but.reduite(0.86) } else { ici };
        self.anims.insert(h, Anim { de, depuis: Instant::now(), demande: None, retard: 0 });
    }

    /// Une image de plus.
    fn avancer(&mut self) {
        let c = config::get();
        let duree = if sans_animation() { 0.0 } else { c.mosaique_duree as f32 / 1000.0 };
        // Départ vif et arrivée douce, avec ou sans un léger dépassement.
        let forme = if c.mosaique_rebond { (0.08, 0.86, 0.14, 1.06) } else { (0.16, 1.0, 0.3, 1.0) };
        let (mut finies, mut refus) = (Vec::new(), Vec::new());
        for (h, a) in &mut self.anims {
            let Some(s) = self.suivies.get_mut(h) else {
                finies.push(*h);
                continue;
            };
            let t = a.depuis.elapsed().as_secs_f32();
            let fini = t >= duree;
            let r = rect(*h);
            // Pas encore arrivée où on l'a demandée : cette appli redessine lentement. On saute
            // des images plutôt que de les empiler.
            if !fini && a.demande.is_some_and(|d| d != r) && a.retard < 4 {
                a.retard += 1;
                continue;
            }
            a.retard = 0;
            if agrandie(*h) && t < 0.6 {
                continue; // elle est en train de reprendre sa taille
            }
            if a.demande.is_none() {
                s.cadre = cadre(*h);
            }
            let z = if fini { s.but } else { a.de.vers(&s.but, courbe(forme, t / duree)) };
            let d = avec_cadre(&z, &s.cadre);
            if a.demande != Some(d) && !poser(*h, &d) {
                refus.push(*h);
            }
            a.demande = Some(d);
            if fini {
                finies.push(*h);
            }
        }
        if !finies.is_empty() {
            finies.iter().for_each(|h| {
                self.anims.remove(h);
            });
            self.verifier = Some(Instant::now() + Duration::from_millis(180));
        }
        for h in refus {
            // Une appli lancée en administrateur : Windows nous interdit d'y toucher.
            self.oublier(h);
            self.libres.insert(h);
            self.relire = Some(Instant::now());
        }
        self.avancer_apercu();
    }

    /// Certaines applis se replacent toutes seules après s'être ouvertes.
    fn verifier_places(&mut self) {
        if self.geste.is_some() {
            return;
        }
        // Envoyée sur un autre écran (Win + Maj + flèche) : elle rejoint sa mosaïque.
        // (Sauf si on vient de l'amener ici : c'est l'appli qui insiste, on la ramène plus bas.)
        let ailleurs = |h: &isize, l: &Lieu| !self.anims.contains_key(h) && !self.suivies[h].amenee.is_some_and(|t| t.elapsed().as_secs() < 2) && !cachee_par_windows(*h) && !unsafe { IsIconic(hwnd(*h)).as_bool() } && self.lieu(*h).is_some_and(|v| v.0 != l.0);
        let parties: Vec<isize> = self.suivies.iter().filter(|(h, s)| ailleurs(h, &s.lieu)).map(|x| *x.0).collect();
        if !parties.is_empty() {
            parties.into_iter().for_each(|h| self.demenager(h));
            return self.arranger(false);
        }
        let mut perdues = Vec::new();
        for (h, s) in &mut self.suivies {
            if unsafe { IsIconic(hwnd(*h)).as_bool() } {
                self.relire = Some(Instant::now()); // réduite sans qu'on l'ait vu
                continue;
            }
            if self.anims.contains_key(h) || agrandie(*h) || plein_ecran(*h) || cachee_par_windows(*h) {
                continue;
            }
            let ici = sans_cadre(&rect(*h), &cadre(*h));
            // Trop grande pour sa place (taille minimale de l'appli) : elle déborde, c'est tout.
            let deborde = (ici.x - s.but.x).abs() < 3.0 && (ici.y - s.but.y).abs() < 3.0 && ici.w > s.but.w - 3.0 && ici.h > s.but.h - 3.0;
            if deborde {
                continue;
            }
            // (Un écart de temps en temps, c'est l'utilisateur ; coup sur coup, c'est l'appli.)
            s.essais = if s.dernier_essai.elapsed().as_secs() < 5 { s.essais + 1 } else { 1 };
            s.dernier_essai = Instant::now();
            if s.essais <= 3 {
                self.anims.insert(*h, Anim { de: ici, depuis: Instant::now(), demande: None, retard: 0 });
            } else {
                perdues.push(*h);
            }
        }
        for h in perdues {
            journal::log(&format!("Mosaïque : {} ne reste pas à sa place, laissée libre", programme(h)));
            self.oublier(h);
            self.libres.insert(h);
            self.relire = Some(Instant::now());
        }
    }

    fn evenement(&mut self, ev: u32, h: isize) {
        let suivie = self.suivies.contains_key(&h);
        match ev {
            EVENT_SYSTEM_FOREGROUND => {
                self.devenir_active(h);
                self.relire_bientot(20);
            }
            EVENT_SYSTEM_MOVESIZESTART if suivie => {
                self.anims.remove(&h);
                self.geste = Some(Geste { h, depart: rect(h), etire: false });
            }
            EVENT_SYSTEM_MOVESIZEEND if self.geste.as_ref().is_some_and(|g| g.h == h) => self.lacher(),
            // Libre jusqu'ici, posée sur un écran qui a une mosaïque.
            EVENT_SYSTEM_MOVESIZEEND if !suivie => self.relire_bientot(20),
            EVENT_OBJECT_LOCATIONCHANGE if suivie => {
                if self.geste.as_ref().is_some_and(|g| g.h == h) {
                    self.suivre_souris();
                } else if !self.anims.contains_key(&h) {
                    self.verifier.get_or_insert(Instant::now() + Duration::from_millis(220));
                }
            }
            EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_SYSTEM_MINIMIZESTART if suivie => self.relire = Some(Instant::now()),
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND if !suivie => self.relire_bientot(20),
            EVENT_OBJECT_UNCLOAKED => self.relire_bientot(20),
            _ => {}
        }
    }

    fn relire_bientot(&mut self, ms: u64) {
        self.relire.get_or_insert(Instant::now() + Duration::from_millis(ms));
    }

    fn reglages(&mut self) {
        self.ecrans = ecrans::tous();
        let c = config::get();
        self.libres.retain(|h| rangeable(*h, &c));
        // Un écran débranché : ses fenêtres vont où Windows les a mises.
        let perdues: Vec<isize> = self.suivies.iter().filter(|(_, s)| !self.ecrans.iter().any(|e| e.cle == s.lieu.0)).map(|x| *x.0).collect();
        perdues.into_iter().for_each(|h| self.demenager(h));
        // Un écran ou un bureau qu'on ne veut plus : ses fenêtres retournent où elles étaient.
        let dehors: Vec<isize> = self.suivies.iter().filter(|(_, s)| !admis(&s.lieu, &c)).map(|x| *x.0).collect();
        for h in dehors {
            let (origine, cle) = (self.suivies[&h].origine, self.suivies[&h].lieu.0.clone());
            self.oublier(h);
            // (Pas si c'était sur un autre écran : elle reste sur le sien.)
            let avant = unsafe { MonitorFromRect(&origine.rcNormalPosition, MONITOR_DEFAULTTONEAREST) };
            if self.ecrans.iter().any(|e| e.cle == cle && e.hmon == avant) {
                remettre(h, &origine);
            }
        }
        self.synchroniser();
    }

    /// Range une fenêtre là où elle est maintenant (autre écran, autre bureau virtuel).
    fn demenager(&mut self, h: isize) {
        let Some((origine, but)) = self.suivies.get(&h).map(|s| (s.origine, s.but)) else { return };
        self.oublier(h);
        self.adopter(h, None);
        if let Some(s) = self.suivies.get_mut(&h) {
            (s.origine, s.but) = (origine, but);
        }
    }

    fn devenir_active(&mut self, h: isize) {
        if self.suivies.contains_key(&h) {
            self.active = h;
            if self.grande.is_some_and(|g| g != h) {
                self.grande = None;
                self.arranger(false);
            }
        }
        self.border();
    }

    /// Un bord de couleur autour de la fenêtre active.
    fn border(&mut self) {
        let c = config::get();
        let voulue = if c.mosaique_bord && self.suivies.contains_key(&self.active) { self.active } else { 0 };
        if self.bordee != voulue {
            if self.bordee != 0 {
                bord(self.bordee, None);
            }
            if voulue != 0 {
                bord(voulue, Some(reglages::accent()));
            }
            self.bordee = voulue;
        }
    }

    // --- Clavier ---

    /// Ce qui se voit en ce moment, tous écrans confondus.
    fn places(&self) -> Vec<(isize, Zone)> {
        self.suivies.iter().filter(|(h, _)| !cachee_par_windows(**h)).map(|(h, s)| (*h, s.but)).collect()
    }

    fn ordre(&mut self, o: Ordre) {
        let devant = unsafe { GetForegroundWindow() }.0 as isize;
        if o == Ordre::Liberer {
            return self.liberer(devant);
        }
        let h = if self.suivies.contains_key(&devant) { devant } else { self.active };
        if !self.suivies.contains_key(&h) {
            return;
        }
        match o {
            Ordre::Aller(d) => {
                if let Some(v) = voisine(&self.places(), h, d) {
                    dock::activate(hwnd(v));
                    self.devenir_active(v);
                }
            }
            Ordre::Deplacer(d) => {
                if let Some(v) = voisine(&self.places(), h, d) {
                    self.echanger(h, v);
                    self.arranger(false);
                }
            }
            Ordre::Agrandir => {
                self.grande = if self.grande == Some(h) { None } else { Some(h) };
                unsafe {
                    let _ = SetWindowPos(hwnd(h), HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
                }
                self.arranger(false);
            }
            Ordre::Tourner => {
                let l = self.suivies[&h].lieu.clone();
                if self.arbres.get_mut(&l).is_some_and(|a| a.tourner(h)) {
                    self.arranger(false);
                }
            }
            Ordre::Liberer => {}
        }
    }

    /// Même entre deux écrans.
    fn echanger(&mut self, a: isize, b: isize) {
        let (la, lb) = (self.suivies[&a].lieu.clone(), self.suivies[&b].lieu.clone());
        const ATTENTE: isize = -1;
        for (l, de, vers) in [(&la, a, ATTENTE), (&lb, b, a), (&la, ATTENTE, b)] {
            if let Some(x) = self.arbres.get_mut(l) {
                x.remplacer(de, vers);
            }
        }
        for (h, l) in [(a, lb), (b, la)] {
            if let Some(s) = self.suivies.get_mut(&h) {
                s.lieu = l;
            }
        }
        self.grande = None;
    }

    fn liberer(&mut self, h: isize) {
        if let Some(s) = self.suivies.get(&h) {
            // Comme elle était, au milieu de sa place si elle était agrandie.
            let (o, but) = (zone(&s.origine.rcNormalPosition), s.but);
            let (w, hh) = (o.w.min(but.w.max(700.0)), o.h.min(but.h.max(500.0)));
            let (cx, cy) = but.centre();
            self.oublier(h);
            self.libres.insert(h);
            poser(h, &avec_cadre(&Zone { x: cx - w / 2.0, y: cy - hh / 2.0, w, h: hh }, &[0.0; 4]));
            unsafe {
                let _ = SetWindowPos(hwnd(h), HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
            self.arranger(false);
        } else if self.libres.remove(&h) {
            self.relire = Some(Instant::now());
        }
    }

    // --- Souris ---

    fn suivre_souris(&mut self) {
        let Some(g) = &mut self.geste else { return };
        let (h, r, d) = (g.h, rect(g.h), g.depart);
        if (r.right - r.left, r.bottom - r.top) != (d.right - d.left, d.bottom - d.top) && !agrandie(h) && (r.left == d.left || r.right == d.right) && (r.top == d.top || r.bottom == d.bottom) {
            g.etire = true;
        }
        if !g.etire {
            self.apercu_but = self.depot(souris()).map(|x| x.1);
            return;
        }
        // Les voisines suivent le bord qu'on tire, sans animation.
        let c = config::get();
        let Some(s) = self.suivies.get(&h) else { return };
        let (z, l) = (sans_cadre(&r, &s.cadre), s.lieu.clone());
        let Some((tout, ecart)) = self.espace(&l, &c) else { return };
        let Some(a) = self.arbres.get_mut(&l) else { return };
        for (bouge, bord, v) in [(r.left != d.left, Dir::Gauche, z.x), (r.right != d.right, Dir::Droite, z.x + z.w), (r.top != d.top, Dir::Haut, z.y), (r.bottom != d.bottom, Dir::Bas, z.y + z.h)] {
            if bouge {
                a.etirer(h, bord, v, tout, ecart);
            }
        }
        for (v, p) in a.placer(tout, ecart) {
            let Some(s) = self.suivies.get_mut(&v) else { continue };
            s.but = p;
            if v != h {
                self.anims.remove(&v);
                poser(v, &avec_cadre(&p, &s.cadre));
            }
        }
    }

    /// Où la fenêtre tirée se poserait si on la lâchait : l'arbre qui en résulte, et sa place.
    fn depot(&self, (x, y): (f32, f32)) -> Option<((Lieu, Arbre), Zone)> {
        let h = self.geste.as_ref()?.h;
        let c = config::get();
        let e = self.ecrans.iter().find(|e| zone(&e.rect).contient(x, y))?;
        let l = (e.cle.clone(), self.suivies.get(&h)?.lieu.1);
        if !admis(&l, &c) {
            return None;
        }
        let (tout, ecart) = espace(e, &c);
        let mut a = self.arbres.get(&l).cloned().unwrap_or_default();
        let cible = a.placer(tout, ecart).into_iter().find(|(_, z)| z.contient(x, y));
        match cible {
            Some((v, _)) if v == h => return None, // chez elle
            None if !a.vide() => return None,      // dans un écart
            _ => {}
        }
        a.retirer(h);
        // (Sans elle, les autres ont grandi : le bord visé est celui qu'on voit.)
        a.inserer(h, cible.map(|x| x.0), cible.map(|(_, z)| z.bord_proche(x, y)), tout, ecart);
        let z = a.placer(tout, ecart).into_iter().find(|x| x.0 == h)?.1;
        Some(((l, a), z))
    }

    fn lacher(&mut self) {
        let Some(g) = &self.geste else { return };
        let (h, etire, deplacee) = (g.h, g.etire, rect(g.h) != g.depart);
        if !etire && deplacee {
            if self.sortie(h, souris()) {
                self.arranger(false);
                return self.border();
            }
            if let Some(((l, a), _)) = self.depot(souris()) {
                if let Some(s) = self.suivies.get_mut(&h) {
                    if let Some(v) = self.arbres.get_mut(&s.lieu) {
                        v.retirer(h);
                    }
                    s.lieu = l.clone();
                }
                self.arbres.insert(l, a);
                self.arbres.retain(|_, a| !a.vide());
            }
            self.grande = None;
        }
        self.finir_geste();
        self.arranger(false);
    }

    /// Lâchée sur un écran sans mosaïque : elle y reste, libre, avec la taille qu'elle avait.
    fn sortie(&mut self, h: isize, (x, y): (f32, f32)) -> bool {
        let c = config::get();
        let Some(e) = self.ecrans.iter().find(|e| zone(&e.rect).contient(x, y)) else { return false };
        let Some(s) = self.suivies.get(&h).filter(|s| !admis(&(e.cle.clone(), s.lieu.1), &c)) else { return false };
        let (r, o, place) = (zone(&rect(h)), zone(&s.origine.rcNormalPosition), zone(&e.travail));
        let (w, hh) = (o.w.min(place.w), o.h.min(place.h));
        // Son titre reste sous la souris.
        let part = ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
        self.oublier(h);
        self.grande = None;
        poser(h, &avec_cadre(&Zone { x: x - part * w, y: r.y.max(place.y), w, h: hh }, &[0.0; 4]));
        true
    }

    fn finir_geste(&mut self) {
        self.geste = None;
        (self.apercu_ici, self.apercu_but) = (None, None);
        unsafe {
            let _ = ShowWindow(self.apercu, SW_HIDE);
        }
    }

    fn apercu_bouge(&self) -> bool {
        match (self.apercu_ici, self.apercu_but) {
            (Some(a), Some(b)) => !proche(&a, &b),
            (None, None) => false,
            _ => true,
        }
    }

    fn avancer_apercu(&mut self) {
        let Some(g) = &self.geste else { return };
        unsafe {
            match (self.apercu_ici, self.apercu_but) {
                (_, None) => {
                    self.apercu_ici = None;
                    let _ = ShowWindow(self.apercu, SW_HIDE);
                }
                (ici, Some(b)) => {
                    let z = ici.map_or(b.reduite(0.92), |a| a.vers(&b, 0.28));
                    let z = if proche(&z, &b) { b } else { z };
                    self.apercu_ici = Some(z);
                    let r = avec_cadre(&z, &[0.0; 4]);
                    // Juste derrière la fenêtre qu'on tient.
                    let _ = SetWindowPos(self.apercu, hwnd(g.h), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
            }
        }
    }

    /// Remet chaque fenêtre où elle était avant le mode.
    fn tout_remettre(&mut self) {
        if self.bordee != 0 {
            bord(self.bordee, None);
        }
        // La fenêtre active en dernier, pour qu'elle reste devant.
        let active = self.active;
        let mut l: Vec<(isize, Suivie)> = self.suivies.drain().collect();
        l.sort_by_key(|x| x.0 == active);
        for (h, s) in l {
            remettre(h, &s.origine);
        }
        unsafe {
            let _ = DestroyWindow(self.apercu);
        }
        if let Ok(mut a) = APPLIS.lock() {
            a.clear();
        }
    }
}

/// Le bureau invisible des essais n'a pas de souris : sa place y est donnée ici.
#[cfg(test)]
static SOURIS_ESSAI: Mutex<Option<(f32, f32)>> = Mutex::new(None);

fn souris() -> (f32, f32) {
    #[cfg(test)]
    if let Some(p) = *SOURIS_ESSAI.lock().unwrap() {
        return p;
    }
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x as f32, p.y as f32)
}

fn proche(a: &Zone, b: &Zone) -> bool {
    (a.x - b.x).abs() < 1.5 && (a.y - b.y).abs() < 1.5 && (a.w - b.w).abs() < 1.5 && (a.h - b.h).abs() < 1.5
}

fn creer_apercu() -> HWND {
    const CLASSE: PCWSTR = w!("FerrisdeskMosaique");
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let a = reglages::accent();
        let couleur = COLORREF((a[2] as u32) << 16 | (a[1] as u32) << 8 | a[0] as u32);
        RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, hbrBackground: CreateSolidBrush(couleur), lpszClassName: CLASSE, ..Default::default() });
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let h = CreateWindowExW(ex, CLASSE, w!(""), WS_POPUP, 0, 0, 10, 10, HWND::default(), HMENU::default(), hinst, None).unwrap_or_default();
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 90, LWA_ALPHA);
        let rond = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &rond as *const _ as *const c_void, 4);
        h
    }
}

/// Reçoit aussi ce que Windows annonce à toutes les fenêtres.
extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Écran branché, ou place prise par le dock : on se range à nouveau.
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
                SetTimer(h, 1, 500, None);
                LRESULT(0)
            }
            WM_TIMER => {
                let _ = KillTimer(h, 1);
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_REGLAGES, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[link(name = "user32")]
    extern "system" {
        fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
        fn SetThreadDesktop(h: isize) -> i32;
    }

    const OUVRIR: u32 = WM_APP + 1;

    /// Une appli d'essai, dont le fil ouvre une fenêtre à chaque demande.
    struct Appli {
        fil: u32,
        ouvertes: Arc<Mutex<Vec<isize>>>,
    }

    extern "system" fn fenetre(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }

    impl Appli {
        fn nouvelle(bureau: isize) -> Self {
            let (tx, rx) = channel();
            let ouvertes = Arc::new(Mutex::new(Vec::new()));
            let o = ouvertes.clone();
            std::thread::spawn(move || unsafe {
                assert!(SetThreadDesktop(bureau) != 0);
                let mut m = MSG::default();
                let _ = PeekMessageW(&mut m, HWND::default(), 0, 0, PM_NOREMOVE);
                RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(fenetre), lpszClassName: w!("FerrisdeskEssaiMosaique"), ..Default::default() });
                tx.send(GetCurrentThreadId()).unwrap();
                while GetMessageW(&mut m, HWND::default(), 0, 0).as_bool() {
                    if m.message == OUVRIR && m.hwnd.is_invalid() {
                        let n = m.wParam.0 as i32;
                        // Une sur dix : une boîte fixe, qu'on ne range pas.
                        let style = if n % 10 == 9 { WS_OVERLAPPED | WS_CAPTION } else { WS_OVERLAPPEDWINDOW };
                        let h = CreateWindowExW(WS_EX_LEFT, w!("FerrisdeskEssaiMosaique"), w!("Essai"), style | WS_VISIBLE, 60 + 90 * n, 50 + 40 * n, 640, 420, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
                        o.lock().unwrap().push(h.0 as isize);
                    } else {
                        DispatchMessageW(&m);
                    }
                }
            });
            Self { fil: rx.recv().unwrap(), ouvertes }
        }

        fn ouvrir(&self, n: usize) -> isize {
            let avant = self.ouvertes.lock().unwrap().len();
            unsafe { PostThreadMessageW(self.fil, OUVRIR, WPARAM(n), LPARAM(0)).unwrap() };
            for _ in 0..200 {
                if let Some(h) = self.ouvertes.lock().unwrap().get(avant) {
                    return *h;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("pas ouverte");
        }
    }

    #[test]
    fn place_du_dock_et_de_l_ilot() {
        let r = |l, t, d, b| RECT { left: l, top: t, right: d, bottom: b };
        let e = ecrans::Ecran { cle: "e".into(), hmon: HMONITOR::default(), principal: true, rect: r(0, 0, 2000, 1000), travail: r(0, 0, 2000, 960), echelle: 1.0 };
        let base = Config { ilot: false, dock: false, mosaique_ecart: 10, dock_taille: 50, dock_auto: false, ..Default::default() };
        let vu = |c: &Config| {
            let z = espace(&e, c).0;
            (z.x as i32, z.y as i32, (z.x + z.w) as i32, (z.y + z.h) as i32)
        };
        assert_eq!(vu(&base), (10, 10, 1990, 950));
        // À côté de la barre des tâches, puis à sa place (déjà réservée ou pas : compté une fois).
        let d = Config { dock: true, dock_barre: false, dock_cote: DockCote::Bas, ..base.clone() };
        assert_eq!(vu(&d).3, 960 - 74 - 10);
        assert_eq!(vu(&Config { dock_barre: true, ..d.clone() }).3, 1000 - 74 - 10);
        assert_eq!(vu(&Config { dock_auto: true, dock_auto_max: false, ..d.clone() }), vu(&base));
        assert_eq!(vu(&Config { dock_cote: DockCote::Gauche, ..d.clone() }), (84, 10, 1990, 950));
        // L'îlot sous un dock en haut.
        let i = Config { ilot: true, ilot_taille: 100, ilot_style: IlotStyle::Encoche, ilot_ligne: false, ilot_auto: false, ..base };
        assert_eq!(vu(&i).1, 42);
        assert_eq!(vu(&Config { dock: true, dock_barre: true, dock_cote: DockCote::Haut, ..i.clone() }).1, 74 + 42);
        assert_eq!(vu(&Config { ilot_ligne: true, ..i.clone() }).1, 10);
        // La barre garde sa place : comptée une seule fois, avec ou sans dock au-dessus.
        let barre = Config { ilot_style: IlotStyle::Barre, ..i };
        let vu = |c: &Config, haut: i32| espace(&ecrans::Ecran { travail: r(0, haut, 2000, 960), ..e.clone() }, c).0.y as i32;
        assert_eq!(vu(&barre, 30), 40);
        assert_eq!(vu(&Config { dock: true, dock_barre: false, dock_cote: DockCote::Haut, ..barre }, 104), 74 + 40);
    }

    fn attendre(quoi: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed().as_millis() < 3000, "{quoi}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn vue(h: isize) -> Zone {
        sans_cadre(&rect(h), &cadre(h))
    }

    /// Le mode entier sur un bureau invisible, avec de vraies fenêtres (dossier d'essai) :
    /// `cargo test --release mosaique_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mosaique_reelle() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| {
            *c = Config::default();
            c.mosaique_bord = false;
        });
        let bureau = unsafe { CreateDesktopW(w!("FerrisdeskEssaiMosaique"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null()) };
        assert!(bureau != 0);
        std::thread::spawn(move || {
            unsafe { assert!(SetThreadDesktop(bureau) != 0) };
            let ap = Appli::nouvelle(bureau);
            let (a, b) = (ap.ouvrir(0), ap.ouvrir(1));
            let boite = ap.ouvrir(9);
            let avant = [a, b, boite].map(rect);
            let (tx, fini) = channel();
            std::thread::spawn(move || unsafe {
                assert!(SetThreadDesktop(bureau) != 0);
                FIL.store(GetCurrentThreadId(), Ordering::Relaxed);
                tourner();
                tx.send(()).unwrap();
            });
            let e = ecrans::tous().remove(0);
            let (tout, ecart) = espace(&e, &config::get());
            let moitie = (tout.w - ecart) / 2.0;
            let place = |h, z: Zone| proche(&vue(h), &z);
            let gauche = Zone { w: moitie, ..tout };
            let droite = Zone { x: tout.x + moitie + ecart, w: moitie, ..tout };
            attendre("deux moitiés", || place(a, gauche) && place(b, droite));
            assert_eq!(rect(boite), avant[2], "la boîte ne bouge pas");
            // Une troisième s'ouvre : elle coupe une place, et le glissement est continu.
            let t = Instant::now();
            let c = ap.ouvrir(2);
            // (Celle qui est active s'écarte.)
            let mut suivi: [Vec<(u128, RECT)>; 2] = Default::default();
            while t.elapsed().as_millis() < 600 {
                for (h, vues) in [a, b].into_iter().zip(&mut suivi) {
                    let r = rect(h);
                    if vues.last().is_none_or(|v| v.1 != r) {
                        vues.push((t.elapsed().as_millis(), r));
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let vues = suivi.into_iter().max_by_key(|v| v.len()).unwrap();
            let toutes = [a, b, c].map(vue);
            println!("{} images pour la fenêtre qui s'écarte, de {} à {} ms ; places {toutes:?}", vues.len(), vues[1].0, vues.last().unwrap().0);
            assert!(vues.len() > 8 && vues.last().unwrap().0 < 500);
            let aire: f32 = toutes.iter().map(|z| z.w * z.h).sum();
            assert!(aire > tout.w * tout.h * 0.95, "tout l'espace sert");
            // Une appli têtue se déplace seule : remise à sa place.
            poser(a, &avant[0]);
            attendre("remise", || place(a, toutes[0]));
            // Au clavier.
            demander(Ordre::Agrandir);
            attendre("tout l'espace", || [a, b, c].into_iter().any(|h| place(h, tout)));
            demander(Ordre::Agrandir);
            attendre("retour", || [a, b, c].into_iter().zip(toutes).all(|(h, z)| place(h, z)));
            demander(Ordre::Deplacer(Dir::Droite));
            attendre("échangée", || !place(a, toutes[0]) && [a, b, c].iter().any(|h| place(*h, toutes[0])));
            // Réduite puis fermée : les autres prennent la place.
            unsafe {
                let _ = ShowWindowAsync(hwnd(c), SW_MINIMIZE);
            }
            attendre("réduite", || [a, b].iter().any(|h| place(*h, gauche)) && [a, b].iter().any(|h| place(*h, droite)));
            unsafe { PostMessageW(hwnd(b), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
            attendre("seule", || place(a, tout));
            // Fin du mode : comme avant.
            unsafe { PostThreadMessageW(FIL.load(Ordering::Relaxed), WM_QUIT, WPARAM(0), LPARAM(0)).unwrap() };
            fini.recv_timeout(Duration::from_secs(2)).unwrap();
            attendre("comme avant", || rect(a) == avant[0]);
            FIL.store(0, Ordering::Relaxed);

            // --- À la souris, sans le fil ---
            let (x, y, z) = (ap.ouvrir(3), ap.ouvrir(4), ap.ouvrir(5));
            unsafe { PostMessageW(hwnd(a), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
            attendre("fermée", || unsafe { !IsWindow(hwnd(a)).as_bool() });
            let mut e = Etat::nouveau();
            e.premiere_fois();
            let finir = |e: &mut Etat| {
                let t = Instant::now();
                while !e.anims.is_empty() && t.elapsed().as_secs() < 3 {
                    e.avancer();
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(60));
            };
            finir(&mut e);
            let buts = |e: &Etat| [x, y, z].map(|h| e.suivies[&h].but);
            assert!([x, y, z].into_iter().zip(buts(&e)).all(|(h, b)| place(h, b)));
            // x, tirée vers le bas de z.
            e.geste = Some(Geste { h: x, depart: rect(x), etire: false });
            let bz = buts(&e)[2];
            let ((l, arbre), prevue) = e.depot((bz.centre().0, bz.y + bz.h * 0.9)).unwrap();
            assert!(e.depot(buts(&e)[0].centre()).is_none(), "chez elle");
            e.arbres.insert(l, arbre);
            e.finir_geste();
            e.arranger(false);
            finir(&mut e);
            assert!(place(x, prevue) && buts(&e)[0].y > buts(&e)[2].y, "{prevue:?}");
            // Le bord entre les deux moitiés, tiré : la voisine suit aussitôt.
            let gauche = [x, y, z].into_iter().min_by_key(|h| e.suivies[h].but.x as i32).unwrap();
            let avant_x = [x, y, z].map(|h| vue(h).x as i32).into_iter().max().unwrap();
            e.geste = Some(Geste { h: gauche, depart: rect(gauche), etire: false });
            let mut r = rect(gauche);
            r.right += 150;
            poser(gauche, &r);
            std::thread::sleep(Duration::from_millis(60));
            e.suivre_souris();
            std::thread::sleep(Duration::from_millis(60));
            let apres_x = [x, y, z].map(|h| vue(h).x as i32).into_iter().max().unwrap();
            assert!((apres_x - avant_x - 150).abs() <= 2, "{avant_x} {apres_x}");
            e.finir_geste();
            // Deux écrans : une nouvelle fenêtre s'ouvre sur celui de la souris, même si l'appli
            // insiste ; une fenêtre remontée reste sur le sien ; sans l'option, rien ne change.
            let ecs = ecrans::tous();
            if ecs.len() > 1 {
                let r2 = ecs[1].rect;
                let milieu = |r: &RECT| ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
                *SOURIS_ESSAI.lock().unwrap() = Some(milieu(&r2));
                let n = ap.ouvrir(6); // demandée sur l'écran principal
                e.synchroniser();
                assert_eq!(e.suivies[&n].lieu.0, ecs[1].cle);
                finir(&mut e);
                assert!(place(n, e.suivies[&n].but) && ecrans::de_fenetre(hwnd(n)) == ecs[1].hmon, "{:?}", vue(n));
                poser(n, &RECT { left: 100, top: 100, right: 700, bottom: 500 });
                std::thread::sleep(Duration::from_millis(60));
                e.verifier_places();
                finir(&mut e);
                assert!(place(n, e.suivies[&n].but) && ecrans::de_fenetre(hwnd(n)) == ecs[1].hmon, "ramenée");
                // Plus tard, l'envoyer ailleurs (Win + Maj + flèche) la change bien de mosaïque.
                e.suivies.get_mut(&n).unwrap().amenee = None;
                poser(n, &RECT { left: 100, top: 100, right: 700, bottom: 500 });
                std::thread::sleep(Duration::from_millis(60));
                e.verifier_places();
                assert_eq!(e.suivies[&n].lieu.0, ecs[0].cle);
                finir(&mut e);
                // Réduite puis remontée : elle revient chez elle, pas sous la souris.
                unsafe {
                    let _ = ShowWindow(hwnd(n), SW_MINIMIZE);
                    e.synchroniser();
                    assert!(!e.suivies.contains_key(&n));
                    let _ = ShowWindow(hwnd(n), SW_RESTORE);
                }
                e.synchroniser();
                assert_eq!(e.suivies[&n].lieu.0, ecs[0].cle);
                finir(&mut e);
                // Comme Steam : en remontant, l'appli file sur l'autre écran, et insiste.
                let la_bas = RECT { left: r2.left + 50, top: r2.top + 50, right: r2.left + 650, bottom: r2.top + 450 };
                unsafe {
                    let _ = ShowWindow(hwnd(n), SW_MINIMIZE);
                    e.synchroniser();
                    let _ = ShowWindow(hwnd(n), SW_RESTORE);
                }
                for _ in 0..2 {
                    poser(n, &la_bas);
                    std::thread::sleep(Duration::from_millis(60));
                    assert!(ecrans::de_fenetre(hwnd(n)) == ecs[1].hmon);
                    e.synchroniser();
                    e.verifier_places();
                    finir(&mut e);
                    assert_eq!(e.suivies[&n].lieu.0, ecs[0].cle);
                    assert!(place(n, e.suivies[&n].but) && ecrans::de_fenetre(hwnd(n)) == ecs[0].hmon, "remontée : {:?}", vue(n));
                }
                // Fermée dans la zone de notification puis rouverte : là où est la souris.
                unsafe {
                    let _ = ShowWindow(hwnd(n), SW_HIDE);
                    e.synchroniser();
                    std::thread::sleep(Duration::from_millis(1100));
                    let _ = ShowWindow(hwnd(n), SW_SHOWNOACTIVATE);
                }
                e.synchroniser();
                assert_eq!(e.suivies[&n].lieu.0, ecs[1].cle);
                finir(&mut e);
                config::update(|c| c.mosaique_souris = false);
                let m = ap.ouvrir(7);
                e.synchroniser();
                assert_eq!(e.suivies[&m].lieu.0, ecs[0].cle);
                config::update(|c| c.mosaique_souris = true);
                // Plus de mosaïque sur l'écran 1 : ses fenêtres reviennent, l'écran 2 garde la sienne.
                let pause = || std::thread::sleep(Duration::from_millis(80));
                let origines = [x, y, z].map(|h| e.suivies[&h].origine.rcNormalPosition);
                let sans = |k: Vec<String>| config::update(move |c| c.mosaique_sans_ecrans = k);
                sans(vec![ecs[0].cle.clone()]);
                e.reglages();
                pause();
                assert!([x, y, z, m].iter().all(|h| !e.suivies.contains_key(h)) && e.suivies.contains_key(&n));
                assert!([x, y, z].into_iter().zip(origines).all(|(h, o)| rect(h) == o), "comme avant");
                // La souris est sur l'écran 2 : ce qui s'ouvre y va, le reste ne bouge pas.
                e.grande = Some(n);
                e.synchroniser();
                assert!(e.grande == Some(n) && !e.suivies.contains_key(&x));
                // Tirée de l'écran 2 vers le 1 : libre, à sa taille.
                e.grande = None;
                e.geste = Some(Geste { h: n, depart: rect(n), etire: false });
                let o = zone(&e.suivies[&n].origine.rcNormalPosition);
                poser(n, &RECT { left: 300, top: 200, right: 1300, bottom: 900 });
                pause();
                *SOURIS_ESSAI.lock().unwrap() = Some((800.0, 210.0));
                assert!(e.depot(souris()).is_none());
                e.lacher();
                pause();
                e.synchroniser();
                let r = zone(&rect(n));
                assert!(!e.suivies.contains_key(&n) && r.w == o.w && r.h == o.h && r.contient(800.0, 210.0), "{r:?}");
                // Et ramenée sur le 2 : rangée de nouveau.
                poser(n, &la_bas);
                pause();
                e.evenement(EVENT_SYSTEM_MOVESIZEEND, n);
                assert!(e.relire.take().is_some());
                e.synchroniser();
                assert_eq!(e.suivies[&n].lieu.0, ecs[1].cle);
                // Une appli qui s'ouvre sur le 1 avec la souris là : laissée tranquille.
                let q = ap.ouvrir(8);
                let ici = rect(q);
                e.synchroniser();
                finir(&mut e);
                assert!(!e.suivies.contains_key(&q) && rect(q) == ici);
                unsafe { PostMessageW(hwnd(q), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
                attendre("fermée", || unsafe { !IsWindow(hwnd(q)).as_bool() });
                // Plus de mosaïque sur ce bureau : nulle part ; puis partout de nouveau.
                let bureau = crate::bureaux::cle(e.suivies[&n].lieu.1);
                sans(vec![]);
                config::update(|c| c.mosaique_sans_bureaux = vec![bureau]);
                e.reglages();
                assert!(e.suivies.is_empty() && e.arbres.is_empty());
                config::update(|c| c.mosaique_sans_bureaux.clear());
                e.reglages();
                finir(&mut e);
                assert!([x, y, z, n, m].into_iter().all(|h| e.suivies.contains_key(&h) && place(h, e.suivies[&h].but)));
                *SOURIS_ESSAI.lock().unwrap() = Some(milieu(&ecs[0].rect));
                for h in [n, m] {
                    unsafe { PostMessageW(hwnd(h), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
                    attendre("fermée", || unsafe { !IsWindow(hwnd(h)).as_bool() });
                }
                e.synchroniser();
                finir(&mut e);
                println!("deux écrans : vérifié");
            }
            // Libérée, puis reprise.
            e.liberer(x);
            assert!(!e.suivies.contains_key(&x) && e.libres.contains(&x));
            e.liberer(x);
            e.synchroniser();
            assert_eq!(e.suivies.len(), 3);
            e.tout_remettre();
        })
        .join()
        .unwrap();
    }
}
