//! Ouvre le menu Démarrer sur l'écran voulu.
//!
//! La touche Windows l'ouvre toujours sur l'écran principal, et déplacer sa fenêtre ne
//! déplace pas ce qu'on voit. On passe donc par l'interface interne de l'Explorateur, qui
//! prend l'écran en paramètre. Elle n'est pas documentée : si une version de Windows ne la
//! propose plus, on se rabat sur la touche Windows.
//!
//! Sur cet écran, Windows 11 ne connaît que deux places pour le menu : à gauche ou au centre,
//! selon l'alignement de sa barre des tâches. Quand le dock remplace la barre, cet alignement
//! ne se voit plus : on peut donc choisir la place la plus proche de l'icône du dock. Le choix
//! de l'utilisateur est noté (`demarrer_origine`) et remis ensuite.

use std::ffi::c_void;

use windows::core::{w, IUnknown, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;

use crate::{config, extras, journal};

const IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
const SID_ECRANS: GUID = GUID::from_u128(0x47094E3A_0CF2_430F_806F_CF9E4F0F12DD);
const IID_ECRANS: GUID = GUID::from_u128(0x4D4C1E64_E410_4FAA_BAFA_59CA069BFEC2);
const SID_LANCEUR: GUID = GUID::from_u128(0x6F86E01C_C649_4D61_BE23_F1322DDECA9D);
const IID_LANCEUR: GUID = GUID::from_u128(0xD8D60399_A0F1_F987_5551_321FD1B49864);

// Rang des méthodes dans ces interfaces (après les trois de IUnknown).
const ECRANS_GET_FROM_HANDLE: usize = 6;
const LANCEUR_SHOW_START_VIEW: usize = 3;
const LANCEUR_IS_VISIBLE: usize = 7;
const LANCEUR_CONNECT_TO_MONITOR: usize = 10;

const TOUCHE_WINDOWS: u16 = 0x5B;

/// Ouvre le menu Démarrer sur cet écran, ou le ferme s'il est déjà ouvert. `change` : sa
/// place vient de changer, l'Explorateur doit avoir le temps de le voir.
pub fn ouvrir(ecran: HMONITOR, change: bool) {
    let ecran = ecran.0 as isize;
    // À part : l'Explorateur peut mettre un moment à répondre, le dock ne doit pas se figer.
    std::thread::spawn(move || unsafe {
        if change {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        if let Err(e) = par_explorateur(ecran as *mut c_void) {
            journal::log(&format!("Démarrer : interface interne indisponible ({e}), touche Windows à la place"));
            extras::keys(&[TOUCHE_WINDOWS]);
        }
        if com {
            CoUninitialize();
        }
    });
}

unsafe fn par_explorateur(ecran: *mut c_void) -> windows::core::Result<()> {
    let shell: IServiceProvider = CoCreateInstance(&IMMERSIVE_SHELL, None, CLSCTX_LOCAL_SERVER)?;
    let lanceur = service(&shell, &SID_LANCEUR, &IID_LANCEUR)?;

    let mut visible = 0i32;
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT = std::mem::transmute(methode(&lanceur, LANCEUR_IS_VISIBLE));
    f(lanceur.as_raw(), &mut visible).ok()?;
    if visible != 0 {
        extras::keys(&[TOUCHE_WINDOWS]); // déjà ouvert : la touche Windows le referme
        return Ok(());
    }

    let ecrans = service(&shell, &SID_ECRANS, &IID_ECRANS)?;
    let mut brut = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT = std::mem::transmute(methode(&ecrans, ECRANS_GET_FROM_HANDLE));
    f(ecrans.as_raw(), ecran, &mut brut).ok()?;
    let cible = objet(brut)?;

    let f: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT = std::mem::transmute(methode(&lanceur, LANCEUR_CONNECT_TO_MONITOR));
    f(lanceur.as_raw(), cible.as_raw()).ok()?;
    let f: unsafe extern "system" fn(*mut c_void, i32, i32) -> HRESULT = std::mem::transmute(methode(&lanceur, LANCEUR_SHOW_START_VIEW));
    f(lanceur.as_raw(), 11, 0).ok()
}

unsafe fn service(shell: &IServiceProvider, sid: &GUID, iid: &GUID) -> windows::core::Result<IUnknown> {
    let mut brut = std::ptr::null_mut();
    (Interface::vtable(shell).QueryService)(shell.as_raw(), sid, iid, &mut brut).ok()?;
    objet(brut)
}

/// Prend possession d'un pointeur COM rendu par Windows.
unsafe fn objet(brut: *mut c_void) -> windows::core::Result<IUnknown> {
    if brut.is_null() {
        return Err(windows::Win32::Foundation::E_POINTER.into());
    }
    Ok(IUnknown::from_raw(brut))
}

unsafe fn methode(o: &IUnknown, rang: usize) -> *const c_void {
    *(*(o.as_raw() as *const *const *const c_void)).add(rang)
}

// ---------------------------------------------------------------------------
// La place du menu

#[cfg(not(test))]
const CLE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
/// Les essais ne touchent pas au vrai réglage de Windows.
#[cfg(test)]
const CLE: PCWSTR = w!("Software\\FerrisdeskEssaiDemarrer");
const VALEUR: PCWSTR = w!("TaskbarAl");
const A_GAUCHE: u32 = 0;
const AU_CENTRE: u32 = 1;
/// Dans `demarrer_origine` : la valeur n'existait pas. Sinon, la valeur + 1 (0 : rien à remettre).
const ABSENTE: u32 = 100;

/// Windows 10 n'a qu'une place pour le menu.
pub fn deux_places() -> bool {
    static OUI: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (La version du Store ne peut pas changer ce réglage de Windows.)
    *OUI.get_or_init(|| !crate::magasin::oui() && unsafe {
        let mut b = [0u16; 16];
        let mut n = std::mem::size_of_val(&b) as u32;
        let r = RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n));
        let t = String::from_utf16_lossy(&b);
        r == ERROR_SUCCESS && t.trim_end_matches('\0').parse::<u32>().is_ok_and(|v| v >= 22000)
    })
}

fn alignement() -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, CLE, VALEUR, RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut n)) };
    (r == ERROR_SUCCESS).then_some(v)
}

/// L'Explorateur surveille cette valeur : il en tient compte aussitôt.
fn ecrire(v: Option<u32>) -> bool {
    unsafe {
        match v {
            Some(v) => RegSetKeyValueW(HKEY_CURRENT_USER, CLE, VALEUR, REG_DWORD.0, Some(&v as *const u32 as *const c_void), 4) == ERROR_SUCCESS,
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, CLE, VALEUR) == ERROR_SUCCESS,
        }
    }
}

/// La place dont le milieu est le plus proche de l'icône (`x` depuis le bord gauche de l'écran).
fn place(x: f32, largeur: f32, echelle: f32) -> u32 {
    // Le menu fait 640 px de large ; à gauche, il est à 12 px du bord.
    let gauche = (12.0 + 320.0) * echelle;
    if x < (gauche + largeur / 2.0) / 2.0 { A_GAUCHE } else { AU_CENTRE }
}

/// Le menu s'ouvrira du côté de l'icône. Vrai si sa place vient de changer.
pub fn suivre(x: f32, largeur: f32, echelle: f32) -> bool {
    let (voulue, avant) = (place(x, largeur, echelle), alignement());
    if !deux_places() || avant.unwrap_or(AU_CENTRE) == voulue {
        return false;
    }
    // Noté avant de changer : même après un plantage, on saura quoi remettre.
    if config::get().demarrer_origine == 0 {
        config::update(|c| c.demarrer_origine = avant.map_or(ABSENTE, |v| v + 1));
    }
    ecrire(Some(voulue))
}

/// Remet l'alignement choisi par l'utilisateur.
pub fn rendre() {
    let v = match config::get().demarrer_origine {
        0 => return,
        ABSENTE => None,
        v => Some(v - 1),
    };
    if alignement() != v && !ecrire(v) {
        journal::log("Démarrer : l'alignement d'origine n'a pas pu être remis");
        return; // on réessaiera
    }
    config::update(|c| c.demarrer_origine = 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        // Écran 1920 × 1080 : un dock court laisse l'icône près du centre, un long l'éloigne.
        assert_eq!(place(700.0, 1920.0, 1.0), AU_CENTRE);
        assert_eq!(place(300.0, 1920.0, 1.0), A_GAUCHE);
        // L'icône est toujours sous le menu, ou à moins de 40 px.
        for (l, e) in [(1920.0f32, 1.0f32), (1920.0, 1.25), (2560.0, 1.5), (1366.0, 1.0)] {
            for x in (40..(l / 2.0) as i32).step_by(5).map(|x| x as f32) {
                let debut = if place(x, l, e) == A_GAUCHE { 12.0 * e } else { l / 2.0 - 320.0 * e };
                assert!(x > debut - 40.0 && x < debut + 640.0 * e + 40.0, "x {x} sur {l} à {e}");
            }
        }
    }

    /// Le réglage de départ est retenu puis remis, qu'il existe ou non. (Clé et dossier d'essai.)
    /// `cargo test --release alignement_remis -- --ignored`
    #[test]
    #[ignore]
    fn alignement_remis() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| c.demarrer_origine = 0);
        for depart in [None, Some(AU_CENTRE), Some(A_GAUCHE)] {
            ecrire(depart);
            assert_eq!(alignement(), depart);
            let loin = suivre(200.0, 1920.0, 1.0);
            assert_eq!((loin, alignement().unwrap_or(9)), (depart != Some(A_GAUCHE), A_GAUCHE));
            assert!(!suivre(200.0, 1920.0, 1.0), "rien à changer la deuxième fois");
            assert!(suivre(900.0, 1920.0, 1.0));
            assert_eq!(alignement(), Some(AU_CENTRE));
            rendre();
            assert_eq!((alignement(), config::get().demarrer_origine), (depart, 0));
        }
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, CLE);
        }
    }
}
