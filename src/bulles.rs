//! Ce que Windows affiche par-dessus tout, repris par l'îlot : la barre de volume et les
//! bulles de notification.
//!
//! Aucun réglage de Windows n'est changé. La barre de volume est recachée dès qu'elle se
//! montre, la bulle est poussée hors de l'écran : Windows les replace lui-même à chaque
//! affichage, donc tout redevient normal si Ferrisdesk s'arrête, même brutalement.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{config, ilot, notifs};

/// Titre de la fenêtre des bulles (Windows en français, en anglais).
const TITRES: [&str; 3] = ["Nouvelle notification", "New notification", "New Notification"];
const HORS_CONTEXTE: u32 = 0; // WINEVENT_OUTOFCONTEXT

thread_local! {
    static SUIVIS: RefCell<Vec<HWINEVENTHOOK>> = const { RefCell::new(Vec::new()) };
    /// La bulle repoussée en ce moment, et le suivi de ses déplacements.
    static BULLE: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

/// Le réglage est-il actif ? (L'îlot doit pouvoir montrer ce qu'on cache.)
fn bulles_voulues() -> bool {
    let c = config::get();
    c.ilot && c.remplace_bulles && c.ilot_notifs && c.ilot_notif_annonce
}

fn volume_voulu() -> bool {
    let c = config::get();
    c.ilot && c.remplace_volume
}

/// Branche ou débranche la surveillance selon les réglages (aussi quand l'Explorateur redémarre).
pub fn config_changed() {
    arreter();
    let suivre = |de: u32, a: u32, f: WINEVENTPROC_, pid: u32| unsafe {
        let h = SetWinEventHook(de, a, None, Some(f), pid, 0, HORS_CONTEXTE);
        if !h.is_invalid() {
            SUIVIS.with(|s| s.borrow_mut().push(h));
        }
    };
    if volume_voulu() {
        // La barre de volume appartient à l'Explorateur.
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid)) };
        suivre(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, montree, pid);
    }
    if bulles_voulues() {
        suivre(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, devoilee, 0);
    }
}

pub fn arreter() {
    lacher();
    for h in SUIVIS.with(|s| std::mem::take(&mut *s.borrow_mut())) {
        unsafe {
            let _ = UnhookWinEvent(h);
        }
    }
}

type WINEVENTPROC_ = unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32);

fn classe(h: HWND) -> String {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

/// La petite barre de Windows : même sorte de fenêtre que Alt+Tab ou la vue des tâches,
/// mais minuscule et dans la moitié basse de l'écran.
fn est_la_barre(h: HWND) -> bool {
    if classe(h) != "XamlExplorerHostIslandWindow" {
        return false;
    }
    unsafe {
        let s = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetWindowRect(h, &mut r);
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        let (w, ht) = ((r.right - r.left) as f32 / s, (r.bottom - r.top) as f32 / s);
        GetWindowTextLengthW(h) == 0 && w < 340.0 && ht < 100.0 && r.top > (mi.rcMonitor.top + mi.rcMonitor.bottom) / 2
    }
}

unsafe extern "system" fn montree(_: HWINEVENTHOOK, _: u32, h: HWND, objet: i32, _: i32, _: u32, _: u32) {
    if objet != 0 || !est_la_barre(h) {
        return;
    }
    // Elle sert aussi à la luminosité : on ne la prend que pour le son.
    let touche = [VK_VOLUME_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE].iter().fold(false, |v, k| (GetAsyncKeyState(k.0 as i32) != 0) | v);
    if ilot::prendre_volume(touche) {
        let _ = ShowWindow(h, SW_HIDE);
    }
}

unsafe extern "system" fn devoilee(_: HWINEVENTHOOK, quoi: u32, h: HWND, objet: i32, _: i32, _: u32, _: u32) {
    if objet != 0 {
        return;
    }
    if quoi == EVENT_OBJECT_CLOAKED {
        if BULLE.with(|b| b.get().0) == h.0 as isize {
            lacher();
        }
        return;
    }
    let mut b = [0u16; 64];
    let n = GetWindowTextW(h, &mut b);
    let titre = String::from_utf16_lossy(&b[..n.max(0) as usize]);
    if !TITRES.contains(&titre.as_str()) || classe(h) != "Windows.UI.Core.CoreWindow" {
        return;
    }
    notifs::relire();
    if !ilot::peut_annoncer() || notifs::refuse() {
        return;
    }
    repousser(h);
    // Une deuxième bulle fait bouger la fenêtre : on la repousse tant qu'elle est là.
    lacher();
    let mut pid = 0u32;
    let fil = GetWindowThreadProcessId(h, Some(&mut pid));
    let suivi = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(bougee), pid, fil, HORS_CONTEXTE);
    BULLE.with(|b| b.set((h.0 as isize, suivi.0 as isize)));
}

unsafe extern "system" fn bougee(_: HWINEVENTHOOK, _: u32, h: HWND, objet: i32, _: i32, _: u32, _: u32) {
    if objet == 0 && BULLE.with(|b| b.get().0) == h.0 as isize {
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_ok() && r.left > -20_000 {
            notifs::relire();
            repousser(h);
        }
    }
}

unsafe fn repousser(h: HWND) {
    let _ = SetWindowPos(h, None, -30_000, -30_000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
}

fn lacher() {
    let (_, suivi) = BULLE.with(|b| b.replace((0, 0)));
    if suivi != 0 {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(suivi as *mut _));
        }
    }
}
