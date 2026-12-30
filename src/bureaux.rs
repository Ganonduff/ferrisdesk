//! Les bureaux virtuels de Windows : leur liste, celui où l'on est, et passer de l'un à l'autre.
//!
//! Windows ne donne aucun moyen officiel de les lister. L'Explorateur tient leur liste dans le
//! registre ; on la lit (sans jamais y écrire) et on se fait prévenir quand elle change.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{w, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::i18n::tr;
use crate::render::{Canvas, Image, Text};

/// Prévient la fenêtre principale : la liste ou le bureau actuel a changé, ou une image est prête.
pub const WM_BUREAUX: u32 = WM_APP + 96;

#[derive(Clone, PartialEq, Debug)]
pub struct Bureau {
    pub id: GUID,
    pub nom: String,
    /// Son fond d'écran, s'il en a un à lui.
    pub fond: Option<PathBuf>,
}

/// Son identifiant, comme on le garde dans les réglages.
pub fn cle(id: u128) -> String {
    format!("{id:032x}")
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Etat {
    pub liste: Vec<Bureau>,
    pub actuel: usize,
}

static ETAT: Mutex<Option<Etat>> = Mutex::new(None);
static PREVENIR: AtomicIsize = AtomicIsize::new(0);

const CLE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops");

fn valeur(cle: &HSTRING, nom: PCWSTR, sorte: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    unsafe {
        let mut n = 0u32;
        RegGetValueW(HKEY_CURRENT_USER, cle, nom, sorte, None, None, Some(&mut n)).ok().ok()?;
        let mut b = vec![0u8; n as usize];
        RegGetValueW(HKEY_CURRENT_USER, cle, nom, sorte, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n)).ok().ok()?;
        b.truncate(n as usize);
        Some(b)
    }
}

fn texte(cle: &HSTRING, nom: PCWSTR) -> Option<String> {
    let b = valeur(cle, nom, RRF_RT_REG_SZ)?;
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&u)).filter(|s| !s.trim().is_empty())
}

/// Les identifiants tels que l'Explorateur les range : 16 octets chacun, à la suite.
fn guids(b: &[u8]) -> Vec<GUID> {
    b.chunks_exact(16)
        .map(|c| GUID {
            data1: u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
            data2: u16::from_le_bytes([c[4], c[5]]),
            data3: u16::from_le_bytes([c[6], c[7]]),
            data4: c[8..16].try_into().unwrap(),
        })
        .collect()
}

fn cle_session() -> String {
    let mut s = 0u32;
    unsafe {
        let _ = windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut s);
    }
    format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SessionInfo\\{s}\\VirtualDesktops")
}

fn lire() -> Etat {
    let cle = unsafe { CLE.to_hstring() }.unwrap_or_default();
    let ids = valeur(&cle, w!("VirtualDesktopIDs"), RRF_RT_REG_BINARY).map(|b| guids(&b)).unwrap_or_default();
    let ici = |c: &HSTRING| valeur(c, w!("CurrentVirtualDesktop"), RRF_RT_REG_BINARY).and_then(|b| guids(&b).first().copied());
    let actuel = ici(&cle).or_else(|| ici(&HSTRING::from(cle_session())));
    etat_de(ids, actuel, &|id| {
        let c = HSTRING::from(format!("{cle}\\Desktops\\{{{id:?}}}"));
        (texte(&c, w!("Name")), texte(&c, w!("Wallpaper")).map(PathBuf::from))
    })
}

fn etat_de(mut ids: Vec<GUID>, actuel: Option<GUID>, details: &dyn Fn(&GUID) -> (Option<String>, Option<PathBuf>)) -> Etat {
    // Tant qu'on n'en a jamais créé, Windows n'écrit aucune liste : il n'y en a qu'un.
    if ids.is_empty() {
        ids.push(actuel.unwrap_or_default());
    }
    let actuel = actuel.and_then(|a| ids.iter().position(|i| *i == a)).unwrap_or(0);
    let liste = ids
        .into_iter()
        .enumerate()
        .map(|(n, id)| {
            let (nom, fond) = details(&id);
            Bureau { id, nom: nom.unwrap_or_else(|| format!("{} {}", tr("Bureau", "Desktop"), n + 1)), fond }
        })
        .collect();
    Etat { liste, actuel }
}

pub fn etat() -> Etat {
    let mut e = ETAT.lock().unwrap_or_else(|e| e.into_inner());
    e.get_or_insert_with(lire).clone()
}

fn prevenir() {
    let h = HWND(PREVENIR.load(Ordering::Relaxed) as *mut c_void);
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(h, WM_BUREAUX, WPARAM(0), LPARAM(0));
        }
    }
}

/// Relit tout, et prévient si quelque chose a changé.
fn relire() {
    let neuf = lire();
    let change = {
        let mut e = ETAT.lock().unwrap_or_else(|e| e.into_inner());
        let c = e.as_ref() != Some(&neuf);
        *e = Some(neuf);
        c
    };
    if change {
        prevenir();
    }
}

/// Suit le registre sur un fil à part, qui dort le reste du temps.
pub fn surveiller(principale: HWND) {
    if PREVENIR.swap(principale.0 as isize, Ordering::Relaxed) != 0 {
        return;
    }
    std::thread::spawn(|| unsafe {
        let mut suivis = Vec::new();
        for c in [CLE.to_hstring().unwrap_or_default(), HSTRING::from(cle_session())] {
            let mut k = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, &c, 0, KEY_READ, &mut k).is_ok() {
                if let Ok(e) = CreateEventW(None, false, false, None) {
                    suivis.push((k, e));
                }
            }
        }
        if suivis.is_empty() {
            return crate::journal::log("Bureaux virtuels : rien à suivre dans le registre");
        }
        let evs: Vec<HANDLE> = suivis.iter().map(|s| s.1).collect();
        let armer = |i: usize| RegNotifyChangeKeyValue(suivis[i].0, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, suivis[i].1, true).is_ok();
        if !(0..suivis.len()).all(armer) {
            return;
        }
        relire();
        loop {
            let i = WaitForMultipleObjects(&evs, false, INFINITE).0 as usize;
            if i >= suivis.len() || !armer(i) {
                return;
            }
            // L'Explorateur écrit plusieurs valeurs d'affilée.
            std::thread::sleep(Duration::from_millis(40));
            relire();
        }
    });
}

// ---------------------------------------------------------------------------
// Aller, créer, fermer

/// Un seul changement à la fois.
static OCCUPE: AtomicBool = AtomicBool::new(false);

fn agir(f: impl FnOnce() + Send + 'static) {
    if OCCUPE.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        f();
        OCCUPE.store(false, Ordering::Release);
    });
}

const WIN: u16 = 0x5B;
const CTRL: u16 = 0x11;
const FLECHE_GAUCHE: u16 = 0x25;
const FLECHE_DROITE: u16 = 0x27;

/// Attend que Windows soit sur ce bureau.
fn arrive(id: &GUID, ms: u64) -> bool {
    for _ in 0..ms / 25 {
        let e = lire();
        if e.liste.get(e.actuel).is_some_and(|b| b.id == *id) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// Windows va là où est la fenêtre qu'on met devant : on en pose une, invisible, sur le bureau
/// voulu, et on l'active. Ce chemin saute droit au but et n'utilise que des fonctions officielles.
fn sauter(id: &GUID) -> bool {
    unsafe {
        let Ok(m) = CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) else { return false };
        let ex = WS_EX_APPWINDOW | WS_EX_LAYERED;
        let Ok(h) = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP, -32000, -32000, 1, 1, HWND::default(), HMENU::default(), None, None) else { return false };
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let mut ok = false;
        // L'Explorateur découvre la fenêtre avec un petit retard.
        for _ in 0..12 {
            if m.MoveWindowToDesktop(h, id).is_ok() {
                ok = true;
                break;
            }
            pomper(20);
        }
        if ok {
            pomper(20);
            crate::dock::activate(h);
            pomper(60);
            ok = arrive(id, 700);
        }
        let _ = DestroyWindow(h);
        ok
    }
}

/// Laisse la petite fenêtre répondre à Windows.
unsafe fn pomper(ms: u128) {
    let t = std::time::Instant::now();
    while t.elapsed().as_millis() < ms {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&m);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn aller_a(id: &GUID) -> bool {
    let e = lire();
    let Some(n) = e.liste.iter().position(|b| b.id == *id) else { return false };
    if n == e.actuel || sauter(id) {
        return true;
    }
    // Sinon, comme au clavier : Win + Ctrl + flèche, un bureau à la fois.
    let e = lire();
    let fleche = if n > e.actuel { FLECHE_DROITE } else { FLECHE_GAUCHE };
    for _ in 0..n.abs_diff(e.actuel) {
        crate::extras::keys(&[WIN, CTRL, fleche]);
        std::thread::sleep(Duration::from_millis(120));
    }
    arrive(id, 800)
}

pub fn aller(n: usize) {
    let Some(b) = etat().liste.get(n).cloned() else { return };
    agir(move || {
        if !aller_a(&b.id) {
            crate::journal::log("Bureaux virtuels : le changement n'a pas abouti");
        }
        relire();
    });
}

/// Nouveau bureau à la fin de la liste ; Windows y va tout de suite.
pub fn creer() {
    agir(|| {
        crate::extras::keys(&[WIN, CTRL, 0x44]);
        std::thread::sleep(Duration::from_millis(300));
        relire();
    });
}

/// Ferme un bureau : Windows met ses fenêtres sur le voisin. On revient là où on était.
pub fn fermer(n: usize) {
    let e = etat();
    if e.liste.len() < 2 {
        return;
    }
    let (Some(b), Some(ici)) = (e.liste.get(n).cloned(), e.liste.get(e.actuel).cloned()) else { return };
    agir(move || {
        // Jamais sans être sûr d'être dessus : le raccourci ferme le bureau où l'on est.
        if aller_a(&b.id) && arrive(&b.id, 100) {
            std::thread::sleep(Duration::from_millis(150));
            crate::extras::keys(&[WIN, CTRL, 0x73]);
            std::thread::sleep(Duration::from_millis(350));
            if ici.id != b.id {
                aller_a(&ici.id);
            }
        }
        relire();
    });
}

// ---------------------------------------------------------------------------
// Leurs fenêtres

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fenetre {
    pub hwnd: isize,
    /// Sa place dans l'écran, de 0 à 1 : gauche, haut, largeur, hauteur.
    pub place: [f32; 4],
}

thread_local! {
    static GESTION: Option<IVirtualDesktopManager> = unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER).ok() };
}

/// Les fenêtres d'un écran, bureau par bureau (dans l'ordre de `e.liste`), la plus en avant d'abord.
pub fn fenetres(e: &Etat, ecran: &RECT) -> Vec<Vec<Fenetre>> {
    let mut out = vec![Vec::new(); e.liste.len()];
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        (*(lp.0 as *mut Vec<HWND>)).push(h);
        TRUE
    }
    let mut toutes: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut toutes as *mut _ as isize));
    }
    let (lw, lh) = ((ecran.right - ecran.left).max(1) as f32, (ecran.bottom - ecran.top).max(1) as f32);
    GESTION.with(|m| {
        for h in toutes {
            unsafe {
                if !crate::dock::fenetre_appli(h) || IsIconic(h).as_bool() {
                    continue;
                }
                let mut cachee = 0u32;
                let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cachee as *mut _ as *mut c_void, 4);
                let n = match m.as_ref().map(|m| m.GetWindowDesktopId(h)) {
                    Some(Ok(id)) if e.liste.len() > 1 => e.liste.iter().position(|b| b.id == id),
                    _ => Some(0),
                };
                let Some(n) = n else { continue };
                // Cachée sur le bureau où l'on est : une appli du Store en veille, pas une fenêtre.
                if (cachee != 0 && n == e.actuel) || (cachee != 0 && !vivante(h)) {
                    continue;
                }
                let mut r = RECT::default();
                if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut c_void, 16).is_err() {
                    let _ = GetWindowRect(h, &mut r);
                }
                let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                if r.right <= r.left || cx < ecran.left || cx >= ecran.right || cy < ecran.top || cy >= ecran.bottom {
                    continue;
                }
                out[n].push(Fenetre {
                    hwnd: h.0 as isize,
                    place: [(r.left - ecran.left) as f32 / lw, (r.top - ecran.top) as f32 / lh, (r.right - r.left) as f32 / lw, (r.bottom - r.top) as f32 / lh],
                });
            }
        }
    });
    out
}

/// Une fenêtre du Store sans son contenu est un cadre vide que Windows garde en réserve.
unsafe fn vivante(h: HWND) -> bool {
    let mut b = [0u16; 64];
    let n = GetClassNameW(h, &mut b).max(0) as usize;
    String::from_utf16_lossy(&b[..n]) != "ApplicationFrameWindow" || FindWindowExW(h, HWND::default(), w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()).is_ok()
}

// ---------------------------------------------------------------------------
// Miniatures (onglet de l'îlot)

type Images = HashMap<PathBuf, Option<Arc<Image>>>;
static FONDS: Mutex<Option<Images>> = Mutex::new(None);

/// Le fond d'écran en petit ; lu sur un fil à part la première fois.
fn fond_petit(p: &Path) -> Option<Arc<Image>> {
    let mut g = FONDS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(x) = m.get(p) {
        return x.clone();
    }
    m.insert(p.to_path_buf(), None);
    let p = p.to_path_buf();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        if let Some(i) = crate::stash::vignette(&p, 320) {
            FONDS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(p, Some(Arc::new(i)));
            prevenir();
        }
    });
    None
}

fn fond_general() -> Option<PathBuf> {
    texte(&HSTRING::from("Control Panel\\Desktop"), w!("Wallpaper")).map(PathBuf::from)
}

fn dans_arrondi((x, y, w, h): (f32, f32, f32, f32), r: f32) -> impl Fn(i32, i32) -> bool {
    move |px, py| {
        let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
        if fx < x || fy < y || fx >= x + w || fy >= y + h {
            return false;
        }
        let (cx, cy) = (fx.max(x + r).min(x + w - r), fy.max(y + r).min(y + h - r));
        (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r
    }
}

/// Le petit écran d'un bureau : son fond, et ses fenêtres là où elles sont.
#[allow(clippy::too_many_arguments)]
pub fn dessiner_mini(c: &mut Canvas, (x, y, w, h): (f32, f32, f32, f32), s: f32, b: &Bureau, fen: &[Fenetre], icones: &mut HashMap<isize, Option<Arc<Image>>>) {
    let r = 7.0 * s;
    let dedans = dans_arrondi((x, y, w, h), r);
    c.fill_round_rect(x, y, w, h, r, [38, 42, 54], 1.0);
    if let Some(im) = b.fond.clone().filter(|p| p.exists()).or_else(fond_general).and_then(|p| fond_petit(&p)) {
        // Remplit l'écran sans se déformer, comme « Remplir » de Windows.
        let k = (w / im.w as f32).max(h / im.h as f32);
        let (ox, oy) = ((im.w as f32 - w / k) / 2.0, (im.h as f32 - h / k) / 2.0);
        for py in y as i32..(y + h).ceil() as i32 {
            for px in x as i32..(x + w).ceil() as i32 {
                if dedans(px, py) {
                    let ix = (ox + (px as f32 - x) / k).clamp(0.0, im.w as f32 - 1.0) as i32;
                    let iy = (oy + (py as f32 - y) / k).clamp(0.0, im.h as f32 - 1.0) as i32;
                    c.blend_premul(px, py, im.px[(iy * im.w + ix) as usize] | 0xFF00_0000, 1.0);
                }
            }
        }
    }
    dessiner_fenetres(c, (x, y, w, h), s, r, fen, icones);
}

/// Les fenêtres en schéma : un petit cadre clair et l'icône de l'appli.
pub fn dessiner_fenetres(c: &mut Canvas, (x, y, w, h): (f32, f32, f32, f32), s: f32, r: f32, fen: &[Fenetre], icones: &mut HashMap<isize, Option<Arc<Image>>>) {
    let dedans = dans_arrondi((x, y, w, h), r);
    for f in fen.iter().rev() {
        let [fx, fy, fw, fh] = f.place;
        let (x0, y0) = (x + fx.max(0.0) * w, y + fy.max(0.0) * h);
        let (x1, y1) = (x + (fx + fw).min(1.0) * w, y + (fy + fh).min(1.0) * h);
        let (lw, lh) = (x1 - x0, y1 - y0);
        if lw < 3.0 || lh < 3.0 {
            continue;
        }
        let rr = (3.0 * s).min(lw / 2.0).min(lh / 2.0);
        let mut t = Canvas::new(lw.ceil() as i32 + 1, lh.ceil() as i32 + 1);
        t.fill_round_rect(0.0, 0.0, lw, lh, rr, [20, 22, 28], 0.55);
        t.fill_round_rect(0.7, 0.7, lw - 1.4, lh - 1.4, rr, [236, 239, 245], 0.92);
        t.fill_round_rect(0.7, 0.7, lw - 1.4, (5.0 * s).min(lh * 0.3), rr, [190, 197, 210], 0.9);
        let ti = (20.0 * s).min(lh * 0.55).min(lw * 0.7);
        if let Some(im) = icones.entry(f.hwnd).or_insert_with(|| crate::dock::window_icon(HWND(f.hwnd as *mut c_void)).map(Arc::new)) {
            t.draw_image(im, ((lw - ti) / 2.0) as i32, ((lh - ti) / 2.0 + 1.5 * s) as i32, ti as i32, 1.0, &|_, _| true);
        }
        for ty in 0..t.h {
            for tx in 0..t.w {
                let (px, py) = (x0 as i32 + tx, y0 as i32 + ty);
                if dedans(px, py) {
                    c.blend_premul(px, py, t.px[(ty * t.w + tx) as usize], 1.0);
                }
            }
        }
    }
}

/// Contour d'un rectangle arrondi (l'intérieur reste tel quel).
pub fn contour(c: &mut Canvas, (x, y, w, h): (f32, f32, f32, f32), r: f32, e: f32, rgb: [u8; 3], op: f32) {
    let sd = |px: f32, py: f32| {
        let qx = (px - x - w / 2.0).abs() - w / 2.0 + r;
        let qy = (py - y - h / 2.0).abs() - h / 2.0 + r;
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
    };
    for py in (y - 1.0) as i32..(y + h + 2.0) as i32 {
        for px in (x - 1.0) as i32..(x + w + 2.0) as i32 {
            let d = sd(px as f32 + 0.5, py as f32 + 0.5);
            // Le trait est posé juste à l'intérieur du bord.
            let a = (0.5 - d).clamp(0.0, 1.0) * (d + e + 0.5).clamp(0.0, 1.0);
            c.blend(px, py, rgb, a * op);
        }
    }
}

/// Le petit écran de l'îlot replié, avec le numéro du bureau dedans. `x` : son bord gauche.
pub fn icone(c: &mut Canvas, gras: &mut Text, x: f32, cy: f32, k: f32, n: usize, fg: [u8; 3], op: f32) {
    let (w, h) = (20.0 * k, 14.5 * k);
    let y = cy - h / 2.0 - 1.5 * k;
    contour(c, (x, y, w, h), 3.2 * k, 1.4 * k, fg, op);
    c.fill_round_rect(x + w / 2.0 - 4.0 * k, y + h + 1.6 * k, 8.0 * k, 1.4 * k, 0.7 * k, fg, op);
    let t = n.to_string();
    let px = 9.5 * k;
    let tw = gras.measure(&t, px);
    gras.draw(c, x + (w - tw) / 2.0, y + h / 2.0 - gras.ascent(px) * 0.62, &t, px, fg, op, &|_, _| true);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Des bureaux inventés, pour les dessins.
    pub(crate) fn exemples(n: usize, actuel: usize) {
        let liste = (0..n).map(|i| Bureau { id: GUID::from_u128(i as u128 + 1), nom: if i == 1 { "Musique".into() } else { format!("Bureau {}", i + 1) }, fond: None }).collect();
        *ETAT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Etat { liste, actuel });
    }

    #[test]
    fn liste_du_registre() {
        let g = GUID::from_u128(0x0FB18818_848D_4CDA_95CD_1EE428E1172B);
        let octets = [0x18, 0x88, 0xB1, 0x0F, 0x8D, 0x84, 0xDA, 0x4C, 0x95, 0xCD, 0x1E, 0xE4, 0x28, 0xE1, 0x17, 0x2B];
        assert_eq!(guids(&octets), [g]);
        assert_eq!(format!("{{{g:?}}}"), "{0FB18818-848D-4CDA-95CD-1EE428E1172B}");
        assert!(guids(&octets[..9]).is_empty());
        let (a, b) = (g, GUID::from_u128(2));
        let e = etat_de(vec![a, b], Some(b), &|i| (if *i == a { Some("Travail".into()) } else { None }, None));
        assert_eq!((e.actuel, e.liste.len(), e.liste[0].nom.as_str()), (1, 2, "Travail"));
        assert!(e.liste[1].nom.ends_with(" 2"));
        // Jamais créé de deuxième bureau : il y en a un quand même.
        assert_eq!(etat_de(vec![], None, &|_| (None, None)).liste.len(), 1);
        assert_eq!(etat_de(vec![a], Some(b), &|_| (None, None)).actuel, 0);
    }

    /// Lit les vrais bureaux, sans rien changer : `cargo test bureaux_reels -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bureaux_reels() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let e = lire();
        let f = fenetres(&e, &crate::ecrans::tous()[0].rect);
        println!("{} bureau(x), actuel {}, fenêtres {:?}", e.liste.len(), e.actuel, f.iter().map(Vec::len).collect::<Vec<_>>());
        assert!(!e.liste.is_empty() && e.actuel < e.liste.len());
    }
}
