//! Ce que le clic droit sur une appli du dock peut proposer de plus que « garder / fermer » :
//!
//! - ses **éléments récents** (la liste de raccourcis que Windows tient pour chaque appli :
//!   documents récents de Word, dossiers de l'Explorateur...), quand Windows connaît
//!   l'identifiant de l'appli (AppUserModelID) ;
//! - les **commandes natives de la fenêtre** (Restaurer, Déplacer, Taille, Réduire,
//!   Agrandir, Fermer), comme le menu système de Windows, avec les mêmes éléments grisés.

use windows::core::{Interface, HSTRING, IUnknown, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY};
use windows::Win32::UI::Shell::{IApplicationDocumentLists, IShellItem, IShellLinkW, ShellExecuteW, ADLT_RECENT, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::i18n::tr;

/// Un élément récent : son nom, et de quoi l'ouvrir.
#[derive(Clone, Debug)]
pub struct Recent {
    pub nom: String,
    pub cible: String,
    pub args: String,
}

/// Commandes natives, dans l'ordre du menu système de Windows.
pub const SC: [u32; 6] = [SC_RESTORE, SC_MOVE, SC_SIZE, SC_MINIMIZE, SC_MAXIMIZE, SC_CLOSE];

/// (nom, disponible) de chaque commande de `SC`, selon l'état de la fenêtre.
pub fn commandes(h: HWND) -> Vec<(&'static str, bool)> {
    unsafe {
        let icone = IsIconic(h).as_bool();
        let agrandie = IsZoomed(h).as_bool();
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let normale = !icone && !agrandie;
        vec![
            (tr("Restaurer", "Restore"), icone || agrandie),
            (tr("Déplacer", "Move"), normale),
            (tr("Taille", "Size"), normale && style & WS_THICKFRAME.0 != 0),
            (tr("Réduire", "Minimize"), !icone && style & WS_MINIMIZEBOX.0 != 0),
            (tr("Agrandir", "Maximize"), !agrandie && style & WS_MAXIMIZEBOX.0 != 0),
            (tr("Fermer", "Close"), true),
        ]
    }
}

/// Exécute la commande `sc` (une valeur de `SC`) sur la fenêtre.
pub fn commande(h: HWND, sc: u32) {
    unsafe {
        let iconique = IsIconic(h).as_bool();
        if sc == SC_RESTORE && iconique {
            crate::dock::activate(h);
            return;
        }
        // Déplacer et Taille se font au clavier, dans la fenêtre : il faut qu'elle soit devant.
        if sc == SC_MOVE || sc == SC_SIZE {
            crate::dock::activate(h);
        }
        let _ = PostMessageW(h, WM_SYSCOMMAND, WPARAM(sc as usize), LPARAM(0));
    }
}

/// L'identifiant (AppUserModelID) de l'appli à qui appartient cette fenêtre, s'il est connu.
pub fn app_id(h: HWND) -> Option<String> {
    id_de(&unsafe { SHGetPropertyStoreForWindow::<_, IPropertyStore>(h) }.ok()?)
}

/// L'AppUserModelID rangé dans les propriétés d'une fenêtre ou d'un raccourci.
pub fn id_de(store: &IPropertyStore) -> Option<String> {
    // PKEY_AppUserModel_ID
    const CLE: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 5 };
    unsafe {
        let valeur = store.GetValue(&CLE).ok()?;
        let p = PropVariantToStringAlloc(&valeur).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.trim().is_empty())
    }
}

/// Les derniers éléments ouverts avec cette appli (au plus `max`).
pub fn recents(id: &str, max: u32) -> Vec<Recent> {
    let mut out = Vec::new();
    unsafe {
        // Classe COM « ApplicationDocumentLists ».
        let clsid = windows::core::GUID::from_u128(0x86BEC222_30F2_47E0_9F25_60D11CD75C28);
        let Ok(listes) = CoCreateInstance::<_, IApplicationDocumentLists>(&clsid, None, CLSCTX_INPROC_SERVER) else { return out };
        if listes.SetAppID(&HSTRING::from(id)).is_err() {
            return out;
        }
        let Ok(tableau) = listes.GetList::<IObjectArray>(ADLT_RECENT, max) else { return out };
        let n = tableau.GetCount().unwrap_or(0);
        for i in 0..n {
            let Ok(o) = tableau.GetAt::<IUnknown>(i) else { continue };
            if let Ok(item) = o.cast::<IShellItem>() {
                let texte = |g| item.GetDisplayName(g).ok().and_then(|p| {
                    let s = p.to_string().ok();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                });
                let nom = texte(SIGDN_NORMALDISPLAY).unwrap_or_default();
                let cible = texte(SIGDN_FILESYSPATH).unwrap_or_default();
                if !nom.is_empty() && !cible.is_empty() {
                    out.push(Recent { nom, cible, args: String::new() });
                }
            } else if let Ok(lien) = o.cast::<IShellLinkW>() {
                let mut desc = [0u16; 260];
                let mut chemin = [0u16; 520];
                let mut args = [0u16; 1024];
                let _ = lien.GetDescription(&mut desc);
                let _ = lien.GetPath(&mut chemin, std::ptr::null_mut(), 0);
                let _ = lien.GetArguments(&mut args);
                let t = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
                let (nom, cible) = (t(&desc), t(&chemin));
                if !cible.is_empty() {
                    out.push(Recent { nom: if nom.is_empty() { cible.rsplit('\\').next().unwrap_or("").to_string() } else { nom }, cible, args: t(&args) });
                }
            }
        }
    }
    out
}

/// Ouvre un élément récent.
pub fn ouvrir(r: &Recent) {
    let cible: Vec<u16> = r.cible.encode_utf16().chain(std::iter::once(0)).collect();
    let args: Vec<u16> = r.args.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(HWND::default(), windows::core::w!("open"), PCWSTR(cible.as_ptr()), if r.args.is_empty() { PCWSTR::null() } else { PCWSTR(args.as_ptr()) }, PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{BOOL, TRUE};

    /// Liste les fenêtres ouvertes avec leur identifiant d'appli et leurs éléments récents :
    /// `cargo test --release liste_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn liste_reelle() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
                if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 && !GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                    (*(lp.0 as *mut Vec<HWND>)).push(h);
                }
                TRUE
            }
            let mut v: Vec<HWND> = Vec::new();
            let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
            for h in v {
                let t = crate::dock::win_title(h);
                let id = app_id(h);
                let r = id.as_deref().map(|i| recents(i, 8)).unwrap_or_default();
                println!("{:40} | id = {:45} | {} récent(s) {:?}", t.chars().take(40).collect::<String>(), id.as_deref().unwrap_or("-"), r.len(), r.iter().take(3).map(|x| x.nom.clone()).collect::<Vec<_>>());
                let c: Vec<_> = commandes(h).into_iter().filter(|c| c.1).map(|c| c.0).collect();
                println!("      commandes : {c:?}");
            }
        }
    }
}
