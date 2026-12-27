//! Hôte de la zone de notification : quand le dock remplace la barre des tâches,
//! Ferrisdesk reçoit lui-même les icônes de notification des applis (Discord, Steam...).
//!
//! Comment : les applis envoient leurs icônes à la fenêtre nommée « Shell_TrayWnd »
//! qu'elles trouvent en premier. Ferrisdesk crée une fenêtre de ce nom, placée devant
//! celle de l'Explorateur, lit chaque message (ajout, changement, retrait d'icône)
//! puis le transmet tel quel à l'Explorateur — qui garde donc toutes ses icônes
//! (si Ferrisdesk s'arrête, rien n'est perdu). Au démarrage, le message « TaskbarCreated »
//! demande aux applis de renvoyer leurs icônes. C'est la méthode des barres des
//! tâches de remplacement (RetroBar, Cairo...).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::render::Image;
use crate::stash;

#[derive(Clone)]
pub struct TrayIcon {
    pub owner: HWND,
    pub id: u32,
    pub guid: Option<GUID>,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    pub hidden: bool,
    pub icon: Option<Arc<Image>>,
}

/// Données d'une icône, telles que Windows les envoie (format 32 bits).
#[repr(C)]
#[allow(non_snake_case)]
struct Nid32 {
    cbSize: u32,
    hWnd: u32,
    uID: u32,
    uFlags: u32,
    uCallbackMessage: u32,
    hIcon: u32,
    szTip: [u16; 128],
    dwState: u32,
    dwStateMask: u32,
    szInfo: [u16; 256],
    uVersion: u32,
    szInfoTitle: [u16; 64],
    dwInfoFlags: u32,
    guidItem: GUID,
    hBalloonIcon: u32,
}

#[repr(C)]
struct TrayData {
    magic: u32,
    message: u32,
    nid: Nid32,
}

const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_STATE: u32 = 0x8;
const NIF_INFO: u32 = 0x10;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x1;

/// Message d'une appli : « voici ma petite icône d'état » (ITaskbarList3).
const TB_OVERLAY: u32 = WM_USER + 79;

struct Host {
    hwnd: HWND,
    /// Fenêtre qui reçoit les messages des boutons de la barre des tâches.
    boutons: HWND,
    icons: Vec<TrayIcon>,
    notify: HWND,
    notify_msg: u32,
}

/// Une bulle demandée par l'icône d'une appli, pour lui rendre le clic.
struct Bulle {
    owner: isize,
    id: u32,
    callback: u32,
    version: u32,
    titre: String,
    texte: String,
}

/// Les dernières bulles, de la plus ancienne à la plus récente.
static BULLES: Mutex<VecDeque<Bulle>> = Mutex::new(VecDeque::new());

/// L'appli dont la bulle a ce titre et ce texte reçoit le clic, comme de Windows. Faux si
/// aucune ne correspond.
pub fn cliquer_bulle(titre: &str, texte: &str) -> bool {
    let Ok(mut l) = BULLES.lock() else { return false };
    // Sans titre, Windows met le texte (ou le nom de l'appli) à la place.
    let meme = |b: &Bulle| if b.titre.is_empty() { b.texte == titre || b.texte == texte } else { b.titre == titre && b.texte == texte };
    let Some(b) = l.iter().rposition(meme).and_then(|i| l.remove(i)) else { return false };
    const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
    unsafe {
        let h = HWND(b.owner as *mut c_void);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let (wp, lp) = if b.version >= 4 {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            (((p.y as u32 & 0xFFFF) << 16 | (p.x as u32 & 0xFFFF)) as usize, ((b.id & 0xFFFF) << 16 | NIN_BALLOONUSERCLICK) as isize)
        } else {
            (b.id as usize, NIN_BALLOONUSERCLICK as isize)
        };
        b.callback != 0 && PostMessageW(h, b.callback, WPARAM(wp), LPARAM(lp)).is_ok()
    }
}

thread_local! {
    static H: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    H.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn running() -> bool {
    with(|_| ()).is_some()
}

/// Les icônes actuelles (sans les icônes cachées par leur appli).
pub fn icons() -> Vec<TrayIcon> {
    with(|h| h.icons.iter().filter(|i| !i.hidden && i.icon.is_some()).cloned().collect()).unwrap_or_default()
}

/// La fenêtre « Shell_TrayWnd » de l'Explorateur (pas la nôtre).
fn explorer_tray() -> HWND {
    let ours = with(|h| h.hwnd).unwrap_or_default();
    let mut found = HWND::default();
    unsafe {
        let mut after = HWND::default();
        while let Ok(h) = FindWindowExW(HWND::default(), after, w!("Shell_TrayWnd"), PCWSTR::null()) {
            if h != ours {
                found = h;
                break;
            }
            after = h;
        }
    }
    found
}

/// Démarre l'hôte. `notify` reçoit `msg` quand la liste d'icônes change.
pub fn start(notify: HWND, msg: u32) {
    if running() {
        return;
    }
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let Ok(hwnd) = CreateWindowExW(ex, w!("Shell_TrayWnd"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(boutons_proc),
            hInstance: hinst,
            lpszClassName: w!("FerrisdeskBoutons"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let boutons = CreateWindowExW(WS_EX_TOOLWINDOW, w!("FerrisdeskBoutons"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), hinst, None).unwrap_or_default();
        // Si Ferrisdesk tourne en administrateur, Windows bloque par défaut les messages
        // des applis normales (UIPI) : on laisse passer ceux des icônes.
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(boutons, TB_OVERLAY, MSGFLT_ALLOW, None);
        // Les applis cherchent cette propriété pour savoir à qui parler.
        let _ = SetPropW(hwnd, TASKBAND, HANDLE(boutons.0));
        H.with(|s| *s.borrow_mut() = Some(Host { hwnd, boutons, icons: Vec::new(), notify, notify_msg: msg }));
        keep_on_top();
        // Les applis renvoient leurs icônes (vers nous, puisqu'on est devant).
        let tc = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = SendNotifyMessageW(HWND_BROADCAST, tc, WPARAM(0), LPARAM(0));
    }
}

const TASKBAND: PCWSTR = w!("TaskbandHWND");

/// Change la fenêtre prévenue (le dock principal a pu être recréé).
pub fn prevenir(notify: HWND) {
    with(|h| h.notify = notify);
}

/// Demande à une appli de reposer sa petite icône d'état (« bouton créé »).
pub fn bouton_cree(h: HWND) {
    unsafe {
        let m = RegisterWindowMessageW(w!("TaskbarButtonCreated"));
        let _ = PostMessageW(h, m, WPARAM(0), LPARAM(0));
    }
}

extern "system" fn boutons_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg < WM_USER {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == TB_OVERLAY {
            let img = if lp.0 == 0 { None } else { stash::icon_to_image(HICON(lp.0 as *mut c_void)).map(Arc::new) };
            crate::pastilles::poser_icone(HWND(wp.0 as *mut c_void), img);
        }
        // Le message continue vers la vraie barre, comme pour les icônes.
        let vraie = GetPropW(explorer_tray(), TASKBAND);
        let mut res = 0usize;
        if !vraie.is_invalid() {
            let _ = SendMessageTimeoutW(HWND(vraie.0), msg, wp, lp, SMTO_ABORTIFHUNG, 500, Some(&mut res));
        }
        LRESULT(res as isize)
    }
}

/// `SHAppBarMessage`, adressé à la vraie barre des tâches. Windows envoie ces demandes à la
/// première « Shell_TrayWnd » : la nôtre. Venues de notre propre processus, elles contiennent
/// alors des données que l'Explorateur ne peut pas lire : il répond oui sans rien réserver.
/// Notre fenêtre passe donc derrière la sienne, le temps de l'appel.
pub fn appbar(msg: u32, abd: &mut windows::Win32::UI::Shell::APPBARDATA) -> usize {
    unsafe {
        if let Some(h) = with(|h| h.hwnd) {
            let _ = SetWindowPos(h, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        let r = windows::Win32::UI::Shell::SHAppBarMessage(msg, abd);
        keep_on_top();
        r
    }
}

/// Reste devant la fenêtre de l'Explorateur (sinon les applis l'écrivent à elle seule).
pub fn keep_on_top() {
    if let Some(h) = with(|h| h.hwnd) {
        unsafe {
            let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

pub fn stop() {
    if let Some(h) = H.with(|s| s.borrow_mut().take()) {
        unsafe {
            let _ = RemovePropW(h.hwnd, TASKBAND);
            let _ = DestroyWindow(h.boutons);
            let _ = DestroyWindow(h.hwnd);
            let _ = UnregisterClassW(w!("Shell_TrayWnd"), GetModuleHandleW(None).unwrap_or_default());
        }
    }
}

fn read_tip(t: &[u16]) -> String {
    let n = t.iter().position(|c| *c == 0).unwrap_or(t.len());
    String::from_utf16_lossy(&t[..n])
}

/// Applique un message d'icône (ajout, modification, retrait, version).
fn handle(data: &TrayData) {
    let n = &data.nid;
    let owner = HWND(n.hWnd as isize as *mut c_void);
    let guid = (n.uFlags & NIF_GUID != 0 && n.guidItem != GUID::zeroed()).then_some(n.guidItem);
    let same = |i: &TrayIcon| match (guid, i.guid) {
        (Some(g), Some(h)) => g == h,
        _ => i.owner == owner && i.id == n.uID,
    };
    let changed = with(|h| {
        match data.message {
            // NIM_ADD, NIM_MODIFY
            0 | 1 => {
                let pos = h.icons.iter().position(same);
                if pos.is_none() && data.message == 1 {
                    return false;
                }
                let idx = pos.unwrap_or_else(|| {
                    h.icons.push(TrayIcon { owner, id: n.uID, guid, callback: 0, version: 0, tip: String::new(), hidden: false, icon: None });
                    h.icons.len() - 1
                });
                let ic = &mut h.icons[idx];
                if n.uFlags & NIF_MESSAGE != 0 {
                    ic.callback = n.uCallbackMessage;
                }
                let texte = crate::notifs::propre(&read_tip(&n.szInfo));
                if n.uFlags & NIF_INFO != 0 && !texte.is_empty() {
                    if let Ok(mut l) = BULLES.lock() {
                        l.push_back(Bulle { owner: owner.0 as isize, id: ic.id, callback: ic.callback, version: ic.version, titre: crate::notifs::propre(&read_tip(&n.szInfoTitle)), texte });
                        while l.len() > 40 {
                            l.pop_front();
                        }
                    }
                }
                if n.uFlags & NIF_TIP != 0 {
                    ic.tip = read_tip(&n.szTip);
                }
                if n.uFlags & NIF_STATE != 0 && n.dwStateMask & NIS_HIDDEN != 0 {
                    ic.hidden = n.dwState & NIS_HIDDEN != 0;
                }
                if n.uFlags & NIF_ICON != 0 && n.hIcon != 0 {
                    // Les icônes sont des objets partagés : on peut les lire directement.
                    ic.icon = unsafe { stash::icon_to_image(HICON(n.hIcon as isize as *mut c_void)) }.map(Arc::new);
                }
                true
            }
            // NIM_DELETE
            2 => {
                let before = h.icons.len();
                h.icons.retain(|i| !same(i));
                before != h.icons.len()
            }
            // NIM_SETVERSION
            4 => {
                if let Some(ic) = h.icons.iter_mut().find(|i| same(i)) {
                    ic.version = n.uVersion;
                }
                false
            }
            _ => false,
        }
    })
    .unwrap_or(false);
    if changed {
        if let Some((nw, m)) = with(|h| (h.notify, h.notify_msg)) {
            unsafe {
                let _ = PostMessageW(nw, m, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Clic sur une icône : on envoie à son appli exactement les messages que la
/// vraie barre des tâches lui enverrait (`x`, `y` : position à l'écran).
pub fn click(icon: &TrayIcon, right: bool, double: bool, x: i32, y: i32) {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(icon.owner, Some(&mut pid));
        // L'appli a le droit de passer devant (pour afficher son menu).
        let _ = AllowSetForegroundWindow(pid);
        let v4 = icon.version >= 4;
        let send = |m: u32| {
            let (wp, lp) = if v4 {
                (((y as u32 & 0xFFFF) << 16 | (x as u32 & 0xFFFF)) as usize, ((icon.id & 0xFFFF) << 16 | (m & 0xFFFF)) as isize)
            } else {
                (icon.id as usize, m as isize)
            };
            let _ = PostMessageW(icon.owner, icon.callback, WPARAM(wp), LPARAM(lp));
        };
        if right {
            send(WM_RBUTTONDOWN);
            send(WM_RBUTTONUP);
            if v4 {
                send(WM_CONTEXTMENU);
            }
        } else if double {
            send(WM_LBUTTONDBLCLK);
            send(WM_LBUTTONUP);
        } else {
            send(WM_LBUTTONDOWN);
            send(WM_LBUTTONUP);
            if v4 {
                send(0x400); // NIN_SELECT
            }
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let explorer = explorer_tray();
        if msg == WM_COPYDATA {
            let cds = &*(lp.0 as *const COPYDATASTRUCT);
            // 1 = icône de notification ; le reste (barres d'applis, position des
            // icônes...) concerne la vraie barre : on le lui transmet simplement.
            if cds.dwData == 1 && cds.cbData as usize >= std::mem::size_of::<TrayData>() - 4 && !cds.lpData.is_null() {
                let data = &*(cds.lpData as *const TrayData);
                handle(data);
            }
            if !explorer.is_invalid() {
                let mut res = 0usize;
                let _ = SendMessageTimeoutW(explorer, msg, wp, lp, SMTO_ABORTIFHUNG, 2000, Some(&mut res));
                return LRESULT(res as isize);
            }
            return LRESULT(1);
        }
        // Autres messages adressés à « la barre des tâches » : pour l'Explorateur.
        if msg >= WM_USER && !explorer.is_invalid() {
            let mut res = 0usize;
            let _ = SendMessageTimeoutW(explorer, msg, wp, lp, SMTO_ABORTIFHUNG, 1000, Some(&mut res));
            return LRESULT(res as isize);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le clic sur une bulle arrive à la bonne appli, une seule fois.
    #[test]
    fn clic_rendu_a_l_appli() {
        unsafe {
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), None, None).unwrap();
            let bulle = |id, callback, version, titre: &str, texte: &str| Bulle { owner: h.0 as isize, id, callback, version, titre: titre.into(), texte: texte.into() };
            BULLES.lock().unwrap().extend([bulle(3, WM_APP + 1, 0, "Orbit", "Mise à jour prête"), bulle(4, WM_APP + 2, 4, "Harbor", "Mise à jour prête"), bulle(5, WM_APP + 3, 0, "", "Sans titre")]);
            let recu = || {
                let mut m = MSG::default();
                PeekMessageW(&mut m, h, WM_APP, WM_APP + 9, PM_REMOVE).as_bool().then(|| (m.message - WM_APP, m.wParam.0, m.lParam.0))
            };
            assert!(!cliquer_bulle("Vinyl", "Mise à jour prête"));
            assert_eq!(recu(), None);
            assert!(cliquer_bulle("Orbit", "Mise à jour prête"));
            assert_eq!(recu(), Some((1, 3, 0x405)));
            assert!(!cliquer_bulle("Orbit", "Mise à jour prête"), "déjà cliquée");
            assert!(cliquer_bulle("Harbor", "Mise à jour prête"));
            assert!(matches!(recu(), Some((2, _, l)) if l == (4 << 16 | 0x405)));
            assert!(cliquer_bulle("Sans titre", ""));
            assert_eq!(recu(), Some((3, 5, 0x405)));
            let _ = DestroyWindow(h);
        }
    }
}
