//! La version du Microsoft Store (paquet MSIX).
//!
//! Le même programme sert aux deux. Dans un paquet, Windows garde à part ce que l'appli écrit
//! dans AppData et dans le registre : les autres programmes ne le voient pas, et tout est
//! effacé à la désinstallation. Alors, dans cette version :
//! - les données (et les fichiers des enclos et du rabat) sont dans %USERPROFILE%\Ferrisdesk ;
//! - le démarrage avec Windows passe par la « tâche de démarrage » du paquet ;
//! - les réglages de Windows qui ne se changent que par le registre ne sont pas proposés ;
//! - les mises à jour viennent du Store.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{h, w, PWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState as Etat};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;

use crate::journal;

/// Ferrisdesk tourne-t-il dans son paquet du Store ?
pub fn oui() -> bool {
    static OUI: OnceLock<bool> = OnceLock::new();
    *OUI.get_or_init(|| {
        if cfg!(test) && std::env::var_os("FERRISDESK_MAGASIN").is_some() {
            return true;
        }
        let mut n = 0u32;
        unsafe { GetCurrentPackageFullName(&mut n, PWSTR::null()) == ERROR_INSUFFICIENT_BUFFER }
    })
}

/// Après une mise à jour par le Store (qui ferme Ferrisdesk), Windows le relance.
pub fn relance_apres_maj() {
    use windows::Win32::System::Recovery::{RegisterApplicationRestart, RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT};
    if oui() {
        if let Err(e) = unsafe { RegisterApplicationRestart(w!(""), RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT) } {
            journal::log(&format!("Relance après une mise à jour du Store non prévue : {e}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Démarrage avec Windows

/// Une réponse de Windows sert deux secondes : les réglages la demandent à chaque dessin.
static LU: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// Exécute `f` sur la tâche de démarrage, hors du fil de l'interface (l'attente l'y bloquerait).
fn tache<R: Send + 'static>(f: impl FnOnce(StartupTask) -> windows::core::Result<R> + Send + 'static) -> Option<R> {
    use windows::Win32::System::Com::{CoIncrementMTAUsage, CO_MTA_USAGE_COOKIE};
    // COM reste prêt entre deux appels : sinon Windows décharge la bibliothèque de ces tâches
    // à la fin du fil, et l'appel suivant plante.
    static COM: std::sync::Once = std::sync::Once::new();
    COM.call_once(|| {
        let _: windows::core::Result<CO_MTA_USAGE_COOKIE> = unsafe { CoIncrementMTAUsage() };
    });
    let r = std::thread::spawn(move || {
        f(StartupTask::GetAsync(h!("Ferrisdesk"))?.get()?)
    })
    .join()
    .ok()?;
    r.map_err(|e| journal::log(&format!("Tâche de démarrage : {e}"))).ok()
}

fn actif(e: Etat) -> bool {
    e == Etat::Enabled || e == Etat::EnabledByPolicy
}

pub fn demarrage() -> bool {
    let Ok(mut lu) = LU.lock() else { return false };
    if let Some((_, v)) = lu.filter(|(t, _)| t.elapsed() < Duration::from_secs(2)) {
        return v;
    }
    let v = tache(|t| t.State()).is_some_and(actif);
    *lu = Some((Instant::now(), v));
    v
}

pub fn choisir_demarrage(on: bool) {
    let e = tache(move |t| {
        if on {
            t.RequestEnableAsync()?.get()
        } else {
            t.Disable()?;
            t.State()
        }
    });
    if let Ok(mut lu) = LU.lock() {
        *lu = None;
    }
    // Refusé dans le Gestionnaire des tâches : seul l'utilisateur peut le remettre, dans Windows.
    if on && e == Some(Etat::DisabledByUser) {
        crate::extras::open_uri(w!("ms-settings:startupapps"));
    }
}

#[cfg(test)]
mod tests {
    /// Dans le vrai paquet, installé en mode développeur (rien ne s'affiche) :
    /// `Invoke-CommandInDesktopPackage … "paquet_reel --ignored --nocapture"`
    #[test]
    #[ignore]
    fn paquet_reel() {
        let mut n = 0u32;
        eprintln!("identité : {:?}", unsafe { super::GetCurrentPackageFullName(&mut n, super::PWSTR::null()) });
        eprintln!("dans le paquet : {}", super::oui());
        eprintln!("données : {}", crate::stash::app_dir().display());
        eprintln!("avant : {:?}", super::tache(|t| t.State()));
        super::choisir_demarrage(true);
        eprintln!("activé : {} {:?}", super::demarrage(), super::tache(|t| t.State()));
        super::choisir_demarrage(false);
        eprintln!("coupé : {} {:?}", super::demarrage(), super::tache(|t| t.State()));
    }

    /// `cargo test` seul n'est pas dans un paquet ; avec FERRISDESK_MAGASIN, on fait comme si.
    #[test]
    fn hors_du_store() {
        let force = std::env::var_os("FERRISDESK_MAGASIN").is_some();
        assert_eq!(super::oui(), force);
        let base = std::env::var(if force { "USERPROFILE" } else { "LOCALAPPDATA" }).unwrap();
        assert_eq!(crate::stash::app_dir(), std::path::Path::new(&base).join("Ferrisdesk"));
    }

    #[test]
    fn donnees_reprises_une_fois() {
        let base = std::env::temp_dir().join(format!("ferrisdesk-copie-{}", std::process::id()));
        let (de, vers) = (base.join("local"), base.join("Ferrisdesk"));
        std::fs::create_dir_all(de.join("Reserve")).unwrap();
        std::fs::write(de.join("Reserve/a.txt"), "1").unwrap();
        crate::stash::copier_une_fois(&de, &vers);
        std::fs::write(de.join("Reserve/a.txt"), "2").unwrap();
        crate::stash::copier_une_fois(&de, &vers);
        assert_eq!(std::fs::read_to_string(vers.join("Reserve/a.txt")).unwrap(), "1", "la deuxième fois, rien n'est écrasé");
        assert!(de.join("Reserve/a.txt").exists() && !base.join("Ferrisdesk.copie").exists());
        let _ = std::fs::remove_dir_all(base);
    }
}
