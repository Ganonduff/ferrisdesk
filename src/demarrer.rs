//! Ouvre le menu Démarrer sur l'écran voulu.
//!
//! La touche Windows l'ouvre toujours sur l'écran principal, et déplacer sa fenêtre ne
//! déplace pas ce qu'on voit. On passe donc par l'interface interne de l'Explorateur, qui
//! prend l'écran en paramètre. Elle n'est pas documentée : si une version de Windows ne la
//! propose plus, on se rabat sur la touche Windows.

use std::ffi::c_void;

use windows::core::{IUnknown, Interface, GUID, HRESULT};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Com::*;

use crate::{extras, journal};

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

/// Ouvre le menu Démarrer sur cet écran, ou le ferme s'il est déjà ouvert.
pub fn ouvrir(ecran: HMONITOR) {
    let ecran = ecran.0 as isize;
    // À part : l'Explorateur peut mettre un moment à répondre, le dock ne doit pas se figer.
    std::thread::spawn(move || unsafe {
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
