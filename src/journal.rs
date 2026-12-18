//! Journal de Ferrisdesk : %LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log.
//!
//! Quand Ferrisdesk se ferme tout seul, il ne laisse aucune trace (la fenêtre n'a pas
//! de console et le profil « release » arrête le programme à la première erreur).
//! Ce journal note ce qui s'est passé : démarrage, panique (message et ligne),
//! plantage (code et adresse), fermeture de la fenêtre principale, fin de session.

use std::io::Write;

use windows::Win32::Foundation::EXCEPTION_BREAKPOINT;
use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::stash;

const MAX: u64 = 256 * 1024;

/// Ajoute une ligne datée au journal (sans jamais échouer).
pub fn log(msg: &str) {
    let t = unsafe { GetLocalTime() };
    let line = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} [{}] {}\n", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, std::process::id(), msg);
    let _ = std::fs::create_dir_all(stash::app_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(stash::app_dir().join("ferrisdesk.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Installe les crochets : panique et plantage sont écrits dans le journal.
pub fn install() {
    let path = stash::app_dir().join("ferrisdesk.log");
    // Journal borné : on repart de zéro s'il devient trop gros.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&path, stash::app_dir().join("ferrisdesk.old.log"));
    }
    std::panic::set_hook(Box::new(|info| {
        let lieu = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        log(&format!("PANIQUE à {lieu} : {msg}"));
    }));
    unsafe extern "system" fn crash(info: *const EXCEPTION_POINTERS) -> i32 {
        if let Some(rec) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
            if rec.ExceptionCode != EXCEPTION_BREAKPOINT {
                log(&format!("PLANTAGE code {:#x} à l'adresse {:p}", rec.ExceptionCode.0, rec.ExceptionAddress));
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH : Windows fait son rapport habituel.
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(crash));
    }
    log("Ferrisdesk démarre");
}
