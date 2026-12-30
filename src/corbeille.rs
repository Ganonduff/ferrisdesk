//! La Corbeille dans le dock : la vraie icône de Windows (vide ou pleine), vider,
//! tout restaurer, et cacher (ou montrer) son icône sur le bureau.

use std::ffi::c_void;

use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, S_OK};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyIcon, DestroyMenu, SW_SHOWNORMAL};

use crate::render::Image;
use crate::stash;

/// L'icône de la Corbeille de Windows, pleine ou vide (même taille que les autres icônes du dock).
pub fn icone(pleine: bool) -> Option<Image> {
    unsafe {
        let mut si = SHSTOCKICONINFO { cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
        SHGetStockIconInfo(if pleine { SIID_RECYCLERFULL } else { SIID_RECYCLER }, SHGSI_SYSICONINDEX, &mut si).ok()?;
        let liste = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32).ok()?;
        let h = liste.GetIcon(si.iSysImageIndex, ILD_TRANSPARENT.0).ok()?;
        let img = stash::icon_to_image(h);
        let _ = DestroyIcon(h);
        img
    }
}

/// Vide la Corbeille (Windows demande confirmation et montre sa progression).
pub fn vider() {
    std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), 0);
    });
}

/// Remet à leur place tous les éléments de la Corbeille (comme « Restaurer tous les éléments »).
pub fn restaurer_tout() {
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        restaurer_si(|_| true);
    });
}

/// Restaure les éléments dont le nom vérifie `choix`. Renvoie le nombre d'éléments visés.
pub fn restaurer_si(choix: impl Fn(&str) -> bool) -> usize {
    unsafe {
        let Ok(bureau) = SHGetDesktopFolder() else { return 0 };
        let Ok(pidl_corbeille) = SHGetSpecialFolderLocation(HWND::default(), CSIDL_BITBUCKET as i32) else { return 0 };
        let dossier: windows::core::Result<IShellFolder> = bureau.BindToObject(pidl_corbeille, None);
        CoTaskMemFree(Some(pidl_corbeille as *const c_void));
        let Ok(dossier) = dossier else { return 0 };
        let mut enumeration: Option<IEnumIDList> = None;
        let _ = dossier.EnumObjects(HWND::default(), (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0) as u32, &mut enumeration);
        let Some(liste) = enumeration else { return 0 };
        let mut retenus: Vec<*mut ITEMIDLIST> = Vec::new();
        loop {
            let mut un = [std::ptr::null_mut::<ITEMIDLIST>()];
            if liste.Next(&mut un, None) != S_OK {
                break;
            }
            let pidl = un[0];
            let mut nom = [0u16; 520];
            let mut s = STRRET::default();
            let garde = dossier.GetDisplayNameOf(pidl, SHGDN_NORMAL, &mut s).is_ok()
                && StrRetToBufW(&mut s, Some(pidl), &mut nom).is_ok()
                && choix(&String::from_utf16_lossy(&nom[..nom.iter().position(|c| *c == 0).unwrap_or(nom.len())]));
            if garde {
                retenus.push(pidl);
            } else {
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }
        let n = retenus.len();
        if n > 0 {
            let enfants: Vec<*const ITEMIDLIST> = retenus.iter().map(|p| *p as *const ITEMIDLIST).collect();
            if let Ok(menu_contextuel) = dossier.GetUIObjectOf::<HWND, IContextMenu>(HWND::default(), &enfants, None) {
                // Le menu doit être « construit » pour que le verbe « undelete » soit connu.
                if let Ok(menu) = CreatePopupMenu() {
                    let _ = menu_contextuel.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL);
                    let info = CMINVOKECOMMANDINFO {
                        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                        lpVerb: PCSTR(b"undelete\0".as_ptr()),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    };
                    let _ = menu_contextuel.InvokeCommand(&info);
                    let _ = DestroyMenu(menu);
                }
            }
        }
        for p in retenus {
            CoTaskMemFree(Some(p as *const c_void));
        }
        n
    }
}

// ---------------------------------------------------------------------------
// Icône de la Corbeille sur le bureau (réglage « Icônes du Bureau » de Windows)

const CLE_CACHEES: [PCWSTR; 2] = [
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel"),
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\ClassicStartMenu"),
];
/// Identifiant de la Corbeille parmi les icônes du bureau.
const ID_CORBEILLE: PCWSTR = w!("{645FF040-5081-101B-9F08-00AA002F954E}");

/// L'icône de la Corbeille est-elle cachée sur le bureau ?
pub fn icone_bureau_cachee() -> bool {
    unsafe {
        let mut hk = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, CLE_CACHEES[0], 0, KEY_READ, &mut hk) != windows::Win32::Foundation::ERROR_SUCCESS {
            return false;
        }
        let mut v = 0u32;
        let mut n = 4u32;
        let ok = RegQueryValueExW(hk, ID_CORBEILLE, None, None, Some(&mut v as *mut u32 as *mut u8), Some(&mut n)) == windows::Win32::Foundation::ERROR_SUCCESS;
        let _ = RegCloseKey(hk);
        ok && v == 1
    }
}

/// Cache ou montre l'icône de la Corbeille sur le bureau, tout de suite.
pub fn cacher_icone_bureau(cacher: bool) {
    if crate::magasin::oui() {
        return; // l'Explorateur ne le verrait pas
    }
    unsafe {
        for cle in CLE_CACHEES {
            let mut hk = HKEY::default();
            if RegCreateKeyExW(HKEY_CURRENT_USER, cle, 0, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut hk, None) == windows::Win32::Foundation::ERROR_SUCCESS {
                let v = u32::from(cacher).to_le_bytes();
                let _ = RegSetValueExW(hk, ID_CORBEILLE, 0, REG_DWORD, Some(&v));
                let _ = RegCloseKey(hk);
            }
        }
        actualiser_bureau();
    }
}

/// Demande à la vue du bureau de se relire (comme « Actualiser »), pour qu'elle tienne
/// compte du réglage tout de suite. Passe par l'objet « Shell » de Windows (IShellView).
fn actualiser_bureau() -> bool {
    use windows::core::{Interface, VARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, IServiceProvider, CLSCTX_ALL};
    unsafe {
        let Ok(fenetres) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) else { return false };
        let place = VARIANT::from(0i32); // CSIDL_DESKTOP
        let racine = VARIANT::default();
        let mut hwnd = 0i32;
        let Ok(bureau) = fenetres.FindWindowSW(&place, &racine, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH) else { return false };
        let Ok(service) = bureau.cast::<IServiceProvider>() else { return false };
        let Ok(navigateur) = service.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else { return false };
        let Ok(vue) = navigateur.QueryActiveShellView() else { return false };
        vue.Refresh().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cache puis remontre l'icône du bureau et compte les icônes affichées :
    /// `cargo test --release icone_bureau_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn icone_bureau_reelle() {
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        let compter = || unsafe {
            let lv = crate::enclos::desktop_listview().expect("bureau introuvable");
            SendMessageW(lv, 0x1004 /* LVM_GETITEMCOUNT */, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0)).0
        };
        let depart = icone_bureau_cachee();
        let n0 = compter();
        cacher_icone_bureau(!depart);
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let n1 = compter();
        let etat1 = icone_bureau_cachee();
        cacher_icone_bureau(depart);
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let n2 = compter();
        println!("cachée au départ : {depart} ; icônes : {n0} -> {n1} (cachée={etat1}) -> {n2}");
        // Le réglage s'écrit et se relit ; l'Explorateur, lui, ne montre pas toujours le
        // changement immédiatement (observé sur Windows 11 26H2 : même après F5).
        assert_eq!(etat1, !depart);
        assert_eq!(icone_bureau_cachee(), depart, "l'état d'origine doit être remis");
        let _ = (n0, n1, n2);
    }

    #[test]
    #[ignore]
    fn icones_vide_et_pleine() {
        let (v, p) = (icone(false), icone(true));
        println!("vide : {:?} ; pleine : {:?}", v.as_ref().map(|i| (i.w, i.h)), p.as_ref().map(|i| (i.w, i.h)));
        assert!(v.is_some() && p.is_some());
        // Deux icônes différentes.
        assert_ne!(v.unwrap().px, p.unwrap().px);
    }

    /// Met un fichier de test à la Corbeille puis le restaure, sans toucher aux autres éléments :
    /// `cargo test --release restauration_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn restauration_reelle() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let nom = format!("ferrisdesk_test_corbeille_{}.txt", std::process::id());
        let chemin = std::env::temp_dir().join(&nom);
        std::fs::write(&chemin, b"test").unwrap();
        // Envoi à la Corbeille (avec annulation possible).
        let mut doubl: Vec<u16> = chemin.as_os_str().to_string_lossy().encode_utf16().collect();
        doubl.extend([0, 0]);
        let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(doubl.as_ptr()), fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0) as u16, ..Default::default() };
        assert_eq!(unsafe { SHFileOperationW(&mut op) }, 0);
        assert!(!chemin.exists(), "le fichier devrait être dans la Corbeille");
        let n = restaurer_si(|n| n.contains(&nom) || n.starts_with("ferrisdesk_test_corbeille_"));
        std::thread::sleep(std::time::Duration::from_millis(800));
        println!("éléments visés : {n} ; fichier de retour : {}", chemin.exists());
        let ok = chemin.exists();
        let _ = std::fs::remove_file(&chemin);
        assert!(n >= 1 && ok, "le fichier aurait dû être restauré");
    }
}
