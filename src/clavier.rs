//! La langue du clavier : celle de la fenêtre où l'on écrit, et en changer.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, PartialEq, Debug)]
pub struct Clavier {
    pub hkl: isize,
    /// « FRA », « ENG » : comme dans la barre de Windows.
    pub court: String,
    /// « Anglais (Canada) · Français (Canada) » : la langue, puis les touches si elles diffèrent.
    pub nom: String,
}

/// Les claviers installés, dans l'ordre de Windows.
pub fn liste() -> Vec<isize> {
    unsafe {
        let n = GetKeyboardLayoutList(None);
        let mut v = vec![HKL::default(); n.max(0) as usize];
        let n = GetKeyboardLayoutList(Some(&mut v));
        v.truncate(n.max(0) as usize);
        v.iter().map(|h| h.0 as isize).collect()
    }
}

/// La fenêtre où l'on écrit, si elle n'est pas à nous.
pub fn cible() -> Option<HWND> {
    unsafe {
        let devant = GetForegroundWindow();
        let mut pid = 0u32;
        let fil = GetWindowThreadProcessId(devant, Some(&mut pid));
        if devant.is_invalid() || pid == std::process::id() {
            return None;
        }
        let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // (Pour une appli du Store, le clavier est dans une fenêtre d'un autre programme.)
        let focus = GetGUIThreadInfo(fil, &mut g).is_ok() && !g.hwndFocus.is_invalid();
        Some(if focus { g.hwndFocus } else { devant })
    }
}

/// Le clavier en cours. Pendant qu'une fenêtre de Ferrisdesk est devant, celui d'avant.
pub fn actuel() -> isize {
    static DERNIER: AtomicIsize = AtomicIsize::new(0);
    let lu = cible().map_or(0, |h| unsafe { GetKeyboardLayout(GetWindowThreadProcessId(h, None)).0 as isize });
    if lu != 0 {
        DERNIER.store(lu, Ordering::Relaxed);
    }
    match DERNIER.load(Ordering::Relaxed) {
        0 => unsafe { GetKeyboardLayout(0).0 as isize },
        d => d,
    }
}

/// Demande à cette fenêtre de passer à ce clavier, comme le fait Windows.
pub fn changer(fenetre: HWND, hkl: isize) {
    if let Err(e) = unsafe { PostMessageW(fenetre, WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl)) } {
        crate::journal::log(&format!("Langue du clavier : la fenêtre refuse ({:#x})", e.code().0));
    }
}

pub fn decrire(hkl: isize) -> Clavier {
    let langue = (hkl & 0xFFFF) as u32;
    let info = |quoi: u32| unsafe {
        let mut b = [0u16; 128];
        let n = GetLocaleInfoW(langue, quoi, Some(&mut b));
        String::from_utf16_lossy(&b[..(n - 1).max(0) as usize])
    };
    let mut nom = info(LOCALE_SLOCALIZEDDISPLAYNAME);
    if let Some(d) = disposition(hkl).filter(|d| *d != nom) {
        nom = format!("{nom} · {d}");
    }
    Clavier { hkl, court: info(LOCALE_SISO639LANGNAME2).to_uppercase(), nom }
}

/// Le nom de la disposition des touches (« Canadien multilingue standard »).
fn disposition(hkl: isize) -> Option<String> {
    const CLE: &str = "SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts";
    let haut = (hkl >> 16) as u32 & 0xFFFF;
    let lire = |cle: &str, nom: PCWSTR| unsafe {
        let mut b = [0u16; 256];
        let mut n = std::mem::size_of_val(&b) as u32;
        let chemin = HSTRING::from(format!("{CLE}\\{cle}"));
        RegGetValueW(HKEY_LOCAL_MACHINE, &chemin, nom, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n)).ok().ok()?;
        // « @…input.dll,-5004 » renvoie à un texte traduit.
        if b[0] == b'@' as u16 {
            let renvoi = b;
            SHLoadIndirectString(PCWSTR(renvoi.as_ptr()), &mut b, None).ok()?;
        }
        let t = String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0)?]);
        (!t.is_empty()).then_some(t)
    };
    let cle = if haut & 0xF000 == 0xF000 {
        // Une variante : son numéro est dans « Layout Id ».
        let id = format!("{:04x}", haut & 0xFFF);
        sous_cles(CLE).into_iter().find(|c| lire(c, w!("Layout Id")).is_some_and(|i| i.eq_ignore_ascii_case(&id)))?
    } else {
        format!("0000{haut:04x}")
    };
    lire(&cle, w!("Layout Display Name")).or_else(|| lire(&cle, w!("Layout Text")))
}

fn sous_cles(cle: &str) -> Vec<String> {
    let mut v = Vec::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(cle), 0, KEY_READ, &mut k).is_err() {
            return v;
        }
        for i in 0.. {
            let mut b = [0u16; 64];
            let mut n = b.len() as u32;
            if RegEnumKeyExW(k, i, windows::core::PWSTR(b.as_mut_ptr()), &mut n, None, windows::core::PWSTR::null(), None, None).is_err() {
                break;
            }
            v.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        let _ = RegCloseKey(k);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        // Français du Canada et anglais des États-Unis, sur leurs claviers habituels.
        let f = decrire(0x1009_0C0C);
        assert_eq!(f.court, "FRA");
        assert!(f.nom.len() > 5 && !f.nom.contains('@'), "{}", f.nom);
        assert_eq!(decrire(0x0409_0409).court, "ENG");
        let l = liste();
        assert!(!l.is_empty());
        for k in l {
            println!("{:?}", decrire(k));
        }
    }

    /// Une fenêtre d'essai change de clavier, à part du bureau de l'utilisateur.
    #[test]
    #[ignore]
    fn changement_reel() {
        std::thread::spawn(|| unsafe {
            let l = liste(); // (vide sur l'autre bureau)
            assert!(!l.is_empty());
            crate::copies::tests::station_a_part();
            let h = CreateWindowExW(WS_EX_LEFT, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            let ici = || GetKeyboardLayout(0).0 as isize;
            println!("{l:x?}, au départ {:x}", ici());
            for k in l.iter().chain(&l) {
                changer(h, *k);
                let mut m = MSG::default();
                while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                assert_eq!(ici(), *k);
            }
        })
        .join()
        .unwrap();
    }
}
