//! Les enclos et les widgets passent un moment devant les fenêtres (raccourci clavier).
//!
//! Un voile sombre se glisse entre eux et les fenêtres : un clic dessus, Échap ou le même
//! raccourci remettent tout à sa place. Ouvrir un fichier ou changer de fenêtre aussi.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{bureaux_vue, dock, enclos, ilot, raccourcis, widgets};

/// Le voile, quand il y en a un : c'est lui qui dit si les enclos sont devant.
static VOILE: AtomicIsize = AtomicIsize::new(0);

const OPACITE: u8 = 120;
/// Le voile s'assombrit, puis surveille si on change de fenêtre.
const FONDU: usize = 1;
const SURVEILLER: usize = 2;

thread_local! {
    static ALPHA: Cell<u8> = const { Cell::new(0) };
    /// La fenêtre où l'on était en appelant les enclos.
    static DEPART: Cell<isize> = const { Cell::new(0) };
}

pub fn actif() -> bool {
    VOILE.load(Ordering::Relaxed) != 0
}

fn placer(h: HWND, apres: HWND, plus: SET_WINDOW_POS_FLAGS) {
    unsafe {
        let _ = SetWindowPos(h, apres, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | plus);
    }
}

/// Met un enclos ou un widget à son rang : posé sur le bureau, ou devant tout.
pub fn ranger(h: HWND) {
    placer(h, if actif() { HWND_TOPMOST } else { HWND_BOTTOM }, SWP_FRAMECHANGED);
}

/// WM_WINDOWPOSCHANGING d'un enclos ou d'un widget : il reste collé au bureau, sous les
/// fenêtres, sauf quand on l'a fait passer devant.
///
/// # Safety
/// `lp` doit être celui de WM_WINDOWPOSCHANGING.
pub unsafe fn garder_au_fond(lp: LPARAM) {
    if !actif() {
        let pos = &mut *(lp.0 as *mut WINDOWPOS);
        pos.hwndInsertAfter = HWND_BOTTOM;
        pos.flags &= !SWP_NOZORDER;
    }
}

fn fenetres() -> Vec<HWND> {
    [enclos::hwnds(), widgets::hwnds(), bureaux_vue::hwnds()].concat()
}

/// La zone que couvre le voile : tous les écrans.
#[cfg(not(test))]
fn zone() -> RECT {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        RECT { left: x, top: y, right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN), bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN) }
    }
}

/// (Dans les tests, il ne couvre qu'un coin de l'écran.)
#[cfg(test)]
fn zone() -> RECT {
    tests::ZONE
}

/// Fait passer les enclos et les widgets devant, ou les remet. Faux s'il n'y en a aucun.
pub fn basculer() -> bool {
    if actif() {
        quitter();
        return true;
    }
    let liste = fenetres();
    if liste.is_empty() {
        return false;
    }
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("FerrisdeskVoile"),
            ..Default::default()
        });
        let z = zone();
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let Ok(v) = CreateWindowExW(ex, w!("FerrisdeskVoile"), w!(""), WS_POPUP, z.left, z.top, z.right - z.left, z.bottom - z.top, HWND::default(), HMENU::default(), hinst, None) else { return false };
        // Une fenêtre de la taille de l'écran passe pour du plein écran : celle-ci n'en est pas une.
        let _ = SetPropW(v, w!("NonRudeHWND"), HANDLE(1 as *mut c_void));
        ALPHA.with(|a| a.set(0));
        DEPART.with(|d| d.set(GetForegroundWindow().0 as isize));
        let _ = SetLayeredWindowAttributes(v, COLORREF(0), 0, LWA_ALPHA);
        VOILE.store(v.0 as isize, Ordering::Relaxed);
        placer(v, HWND_TOPMOST, SWP_SHOWWINDOW);
        // Même s'ils étaient cachés par un double-clic : on les a demandés.
        for h in liste {
            placer(h, HWND_TOPMOST, SWP_SHOWWINDOW);
        }
        dock::remonter();
        ilot::remonter();
        SetTimer(v, FONDU, 15, None);
    }
    raccourcis::echap(true);
    true
}

/// Remet les enclos et les widgets sur le bureau.
pub fn quitter() {
    let v = VOILE.swap(0, Ordering::Relaxed);
    if v == 0 {
        return;
    }
    raccourcis::echap(false);
    unsafe {
        let _ = DestroyWindow(HWND(v as *mut c_void));
    }
    for h in [widgets::hwnds(), bureaux_vue::hwnds()].concat() {
        placer(h, HWND_BOTTOM, SET_WINDOW_POS_FLAGS(0));
    }
    let caches = enclos::hidden();
    for h in enclos::hwnds() {
        placer(h, HWND_BOTTOM, if caches { SWP_HIDEWINDOW } else { SET_WINDOW_POS_FLAGS(0) });
    }
}

/// Un fichier est tiré hors d'un enclos : sans le voile, on peut le lâcher dans la fenêtre
/// qui est derrière. Lâché dans un autre enclos, on continue ; ailleurs, c'est fini.
pub fn pendant_glisser(f: impl FnOnce()) {
    let v = HWND(VOILE.load(Ordering::Relaxed) as *mut c_void);
    if v.is_invalid() {
        return f();
    }
    unsafe {
        let _ = ShowWindow(v, SW_HIDE);
        f();
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let dessous = GetAncestor(WindowFromPoint(p), GA_ROOT);
        if actif() && fenetres().contains(&dessous) {
            let _ = ShowWindow(v, SW_SHOWNOACTIVATE);
        } else {
            quitter();
        }
    }
}

/// On est passé à une autre fenêtre (Alt + Tab, appli ouverte...), pas à l'un de nos menus.
fn fenetre_changee() -> bool {
    unsafe {
        let f = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(f, Some(&mut pid));
        !f.is_invalid() && f.0 as isize != DEPART.with(|d| d.get()) && pid != std::process::id()
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_DISPLAYCHANGE => {
                quitter();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == FONDU => {
                let a = ALPHA.with(|a| {
                    a.set((a.get() + 15).min(OPACITE));
                    a.get()
                });
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), a, LWA_ALPHA);
                if a == OPACITE {
                    let _ = KillTimer(hwnd, FONDU);
                    SetTimer(hwnd, SURVEILLER, 120, None);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if fenetre_changee() {
                    quitter();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Canvas;
    use crate::Surface;
    use windows::Win32::Graphics::Gdi::*;

    pub const ZONE: RECT = RECT { left: 640, top: 300, right: 1280, bottom: 660 };

    fn attendre(ms: u128) {
        let t = std::time::Instant::now();
        let mut m = MSG::default();
        while t.elapsed().as_millis() < ms {
            unsafe {
                while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn photo(nom: &str) {
        let (w, h) = (ZONE.right - ZONE.left, ZONE.bottom - ZONE.top);
        unsafe {
            let s = Surface::new(w, h);
            let ecran = GetDC(HWND::default());
            let _ = BitBlt(s.dc, 0, 0, w, h, ecran, ZONE.left, ZONE.top, SRCCOPY);
            ReleaseDC(HWND::default(), ecran);
            let mut c = Canvas::new(w, h);
            for (d, s) in c.px.iter_mut().zip(std::slice::from_raw_parts(s.bits, (w * h) as usize)) {
                *d = s | 0xFF00_0000;
            }
            crate::render::enregistrer(&c, nom);
        }
    }

    unsafe fn dessus(h: HWND) -> bool {
        GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
    }

    /// Un vrai enclos et un vrai widget passent devant une fenêtre blanche, puis reviennent
    /// (dossier d'essai ; visible 2 s dans un coin de l'écran) :
    /// `FERRISDESK_RENDU=dossier cargo test --release devant_reel -- --ignored`
    #[test]
    #[ignore]
    fn devant_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            assert!(!basculer(), "sans enclos ni widget, rien ne se passe");
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let (w, h) = (ZONE.right - ZONE.left, ZONE.bottom - ZONE.top);
            let fond = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE | WINDOW_STYLE(0x6), ZONE.left, ZONE.top, w, h, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            let e = enclos::essai_ouvrir([ZONE.left + 40, ZONE.top + 40, 280, 200]);
            widgets::init(HWND::default());
            widgets::create_at(0, Some([ZONE.left + 360, ZONE.top + 60, 240, 130]));
            let g = *widgets::hwnds().last().unwrap();
            let _ = SetWindowPos(fond, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            attendre(200);
            assert!(!dessus(e) && !dessus(g));

            assert!(basculer() && actif());
            attendre(600);
            assert!(actif() && dessus(e) && dessus(g));
            photo("devant");
            // Déplacé pendant ce temps, il reste devant.
            let _ = SetWindowPos(e, HWND::default(), ZONE.left + 50, ZONE.top + 50, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            assert!(dessus(e));
            let v = HWND(VOILE.load(Ordering::Relaxed) as *mut c_void);
            SendMessageW(v, WM_LBUTTONUP, WPARAM(0), LPARAM(0));
            assert!(!actif() && !dessus(e) && !dessus(g) && !IsWindow(v).as_bool());
            assert!(IsWindowVisible(e).as_bool());

            // Cachés : ils se montrent, puis se recachent.
            enclos::essai_cacher(true);
            let _ = ShowWindow(e, SW_HIDE);
            assert!(basculer() && IsWindowVisible(e).as_bool());
            assert!(basculer() && !actif() && !IsWindowVisible(e).as_bool());

            // Un glisser-déposer enlève le voile ; lâché ailleurs que sur un enclos, c'est fini.
            enclos::essai_cacher(false);
            basculer();
            let v = HWND(VOILE.load(Ordering::Relaxed) as *mut c_void);
            pendant_glisser(|| assert!(!IsWindowVisible(v).as_bool()));
            quitter();
            assert!(!dessus(e));
            for x in [e, g, fond] {
                let _ = DestroyWindow(x);
            }
        }
    }
}
