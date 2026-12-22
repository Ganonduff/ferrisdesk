//! Le vrai menu clic droit de Windows pour un fichier (Ouvrir avec, Envoyer vers, Copier,
//! Propriétés, menus ajoutés par les applis...), complété par nos propres commandes.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;

use windows::core::{w, Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Nos commandes commencent ici ; celles de Windows restent en dessous.
const NOTRES: u32 = 0x7000;

pub enum Choix {
    Rien,
    /// Commande de Windows, déjà exécutée.
    Windows,
    /// « Renommer » : c'est à la fenêtre qui montre le fichier de le faire.
    Renommer,
    /// Numéro d'une de nos commandes.
    Notre(u32),
}

thread_local! {
    static ACTIF: RefCell<Option<IContextMenu2>> = const { RefCell::new(None) };
    static FENETRE: RefCell<HWND> = const { RefCell::new(HWND(std::ptr::null_mut())) };
}

/// Les sous-menus (« Envoyer vers », « Ouvrir avec ») et les icônes sont remplis par
/// Windows quand la fenêtre du menu lui transmet ces messages.
extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            if let Some(m) = ACTIF.with(|a| a.borrow().clone()) {
                if let Ok(m3) = m.cast::<IContextMenu3>() {
                    let mut r = LRESULT(0);
                    if m3.HandleMenuMsg2(msg, wp, lp, Some(&mut r)).is_ok() {
                        return if msg == WM_MENUCHAR { r } else { LRESULT((msg != WM_INITMENUPOPUP) as isize) };
                    }
                } else if msg != WM_MENUCHAR && m.HandleMenuMsg(msg, wp, lp).is_ok() {
                    return LRESULT((msg != WM_INITMENUPOPUP) as isize);
                }
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// Fenêtre invisible à qui appartient le menu. Elle reste en vie : Windows s'en sert encore
/// après le menu (Propriétés, confirmation de suppression...).
fn fenetre() -> HWND {
    FENETRE.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_invalid() {
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let c = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: w!("FerrisdeskMenu"), ..Default::default() };
                RegisterClassExW(&c);
                *f = CreateWindowExW(WS_EX_TOOLWINDOW, w!("FerrisdeskMenu"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), hinst, None).unwrap_or_default();
            }
        }
        *f
    })
}

/// Construit le menu de Windows pour ce fichier.
unsafe fn construire(chemin: &Path, menu: HMENU, renommer: bool) -> windows::core::Result<IContextMenu> {
    let nom: Vec<u16> = chemin.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    SHParseDisplayName(PCWSTR(nom.as_ptr()), None, &mut pidl, 0, None)?;
    let r = (|| {
        let mut enfant: *mut ITEMIDLIST = std::ptr::null_mut();
        let dossier: IShellFolder = SHBindToParent(pidl, Some(&mut enfant))?;
        let cm: IContextMenu = dossier.GetUIObjectOf(fenetre(), &[enfant as *const ITEMIDLIST], None)?;
        let mut drapeaux = CMF_NORMAL | CMF_ITEMMENU;
        if renommer {
            drapeaux |= CMF_CANRENAME;
        }
        if GetKeyState(VK_SHIFT.0 as i32) < 0 {
            drapeaux |= CMF_EXTENDEDVERBS; // Maj enfoncée : les commandes avancées, comme dans Windows
        }
        cm.QueryContextMenu(menu, 0, 1, NOTRES - 1, drapeaux)?;
        Ok(cm)
    })();
    CoTaskMemFree(Some(pidl as *const c_void));
    r
}

/// Nom interne d'une commande (« rename », « delete »...), s'il existe.
unsafe fn verbe(cm: &IContextMenu, id: u32) -> String {
    let mut b = [0u16; 128];
    let _ = cm.GetCommandString(id as usize, GCS_VERBW, None, PSTR(b.as_mut_ptr() as *mut u8), b.len() as u32);
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)])
}

/// Ouvre le menu sous la souris. `notres` : nos commandes (numéro, texte), ajoutées en bas.
/// `renommer` : la fenêtre qui montre le fichier sait le renommer.
pub fn montrer(chemin: &Path, notres: &[(u32, &str)], renommer: bool) -> Choix {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return Choix::Rien };
        let cm = construire(chemin, menu, renommer);
        if let Err(e) = &cm {
            crate::journal::log(&format!("Menu de Windows indisponible ({e})"));
        }
        if GetMenuItemCount(menu) > 0 {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        for (id, texte) in notres {
            let t: Vec<u16> = texte.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = AppendMenuW(menu, MF_STRING, (NOTRES + id) as usize, PCWSTR(t.as_ptr()));
        }
        let hwnd = fenetre();
        ACTIF.with(|a| *a.borrow_mut() = cm.as_ref().ok().and_then(|c| c.cast().ok()));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, None).0 as u32;
        let choix = match (cmd, &cm) {
            (0, _) => Choix::Rien,
            (c, _) if c >= NOTRES => Choix::Notre(c - NOTRES),
            (c, Ok(cm)) if verbe(cm, c - 1) == "rename" => Choix::Renommer,
            (c, Ok(cm)) => {
                executer(cm, c - 1, chemin, p);
                Choix::Windows
            }
            _ => Choix::Rien,
        };
        ACTIF.with(|a| a.borrow_mut().take());
        let _ = DestroyMenu(menu);
        choix
    }
}

unsafe fn executer(cm: &IContextMenu, id: u32, chemin: &Path, p: POINT) {
    let dossier: Vec<u16> = chemin.parent().unwrap_or(chemin).to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd: fenetre(),
        // Un petit nombre à la place du texte : le rang de la commande.
        lpVerb: PCSTR(id as usize as *const u8),
        lpVerbW: PCWSTR(id as usize as *const u16),
        lpDirectoryW: PCWSTR(dossier.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: p,
        ..Default::default()
    };
    if let Err(e) = cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO) {
        // 0x800704C7 : annulé par l'utilisateur.
        if e.code().0 as u32 != 0x8007_04C7 {
            crate::journal::log(&format!("Menu de Windows : commande refusée ({e})"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Liste le vrai menu d'un fichier, puis le supprime (Corbeille) par la commande du menu :
    /// `cargo test --release menu_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn menu_reel() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let f = std::env::temp_dir().join("ferrisdesk menu.txt");
            std::fs::write(&f, "x").unwrap();
            let menu = CreatePopupMenu().unwrap();
            let cm = construire(&f, menu, true).unwrap();
            let mut verbes = Vec::new();
            for i in 0..GetMenuItemCount(menu) {
                let id = GetMenuItemID(menu, i);
                let mut b = [0u16; 128];
                let n = GetMenuStringW(menu, i as u32, Some(&mut b), MF_BYPOSITION).max(0) as usize;
                let v = if id != 0 && id != u32::MAX { verbe(&cm, id - 1) } else { String::new() };
                println!("{:45} {v}", String::from_utf16_lossy(&b[..n]));
                // Les sous-menus se remplissent à l'ouverture.
                let sous = GetSubMenu(menu, i);
                if !sous.is_invalid() {
                    if let Ok(m) = cm.cast::<IContextMenu2>() {
                        let _ = m.HandleMenuMsg(WM_INITMENUPOPUP, WPARAM(sous.0 as usize), LPARAM(i as isize));
                    }
                    println!("    -> sous-menu : {} élément(s)", GetMenuItemCount(sous));
                }
                verbes.push((v, id));
            }
            for v in ["rename", "delete", "copy", "properties"] {
                assert!(verbes.iter().any(|x| x.0 == v), "{v} absent");
            }
            let copier = verbes.iter().find(|x| x.0 == "copy").unwrap().1;
            assert!(copier < NOTRES);
            let _ = DestroyMenu(menu);
            let _ = std::fs::remove_file(&f);
        }
    }
}
