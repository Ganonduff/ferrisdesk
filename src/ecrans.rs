//! Les écrans branchés, avec un identifiant qui ne change pas quand on les
//! débranche et rebranche (pour retrouver les réglages propres à chacun).

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use crate::config::DockCote;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, IsIconic, WINDOWPLACEMENT};

#[derive(Clone)]
pub struct Ecran {
    pub cle: String,
    pub hmon: HMONITOR,
    pub principal: bool,
    pub rect: RECT,
    pub travail: RECT,
    pub echelle: f32,
}

fn lire(hmon: HMONITOR) -> Option<Ecran> {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            return None;
        }
        // Identifiant matériel de l'écran ; à défaut, le nom de la sortie (\\.\DISPLAY1).
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
        let texte = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
        let mut cle = String::new();
        if EnumDisplayDevicesW(PCWSTR(mi.szDevice.as_ptr()), 0, &mut dd, EDD_GET_DEVICE_INTERFACE_NAME).as_bool() {
            cle = texte(&dd.DeviceID);
        }
        if cle.is_empty() {
            cle = texte(&mi.szDevice);
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        Some(Ecran {
            cle,
            hmon,
            principal: mi.monitorInfo.dwFlags & 1 != 0,
            rect: mi.monitorInfo.rcMonitor,
            travail: mi.monitorInfo.rcWork,
            echelle: dx as f32 / 96.0,
        })
    }
}

/// Où poser une fenêtre de `w` × `h` ouverte depuis le dock : du côté du bureau, à `ecart` du
/// point `ancre`, sans dépasser de l'écran.
pub fn pres_du_dock(cote: DockCote, ancre: (i32, i32), w: i32, h: i32, ecran: &RECT, ecart: i32) -> (i32, i32) {
    let (x, y) = match cote {
        DockCote::Bas => (ancre.0 - w / 2, ancre.1 - h - ecart),
        DockCote::Haut => (ancre.0 - w / 2, ancre.1 + ecart),
        DockCote::Gauche => (ancre.0 + ecart, ancre.1 - h / 2),
        DockCote::Droite => (ancre.0 - w - ecart, ancre.1 - h / 2),
    };
    (x.min(ecran.right - w - 8).max(ecran.left + 8), y.min(ecran.bottom - h - 8).max(ecran.top + 8))
}

/// Tous les écrans, le principal en premier.
pub fn tous() -> Vec<Ecran> {
    unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        (*(lp.0 as *mut Vec<HMONITOR>)).push(h);
        TRUE
    }
    let mut mons: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(each), LPARAM(&mut mons as *mut _ as isize));
    }
    let mut v: Vec<Ecran> = mons.into_iter().filter_map(lire).collect();
    v.sort_by_key(|e| !e.principal);
    v
}

/// Tous les écrans, ou seulement le principal.
pub fn choisis(tout: bool) -> Vec<Ecran> {
    let mut v = tous();
    if !tout {
        v.truncate(1);
    }
    v
}

pub fn par_cle(cle: &str) -> Option<Ecran> {
    tous().into_iter().find(|e| e.cle == cle)
}

/// L'écran où est ce rectangle, et sa place libre. (Bien plus rapide que `par_cle`, qui demande
/// à Windows le nom de chaque écran.)
pub fn place_libre(r: &RECT) -> (HMONITOR, RECT) {
    unsafe {
        let h = MonitorFromRect(r, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(h, &mut mi);
        (h, mi.rcWork)
    }
}

/// L'écran d'une fenêtre (pour une fenêtre réduite : celui où elle reviendra).
pub fn de_fenetre(h: HWND) -> HMONITOR {
    unsafe {
        if IsIconic(h).as_bool() {
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(h, &mut wp).is_ok() {
                return MonitorFromRect(&wp.rcNormalPosition, MONITOR_DEFAULTTONEAREST);
            }
        }
        MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
    }
}
