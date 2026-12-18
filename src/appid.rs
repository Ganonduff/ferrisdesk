//! Reconnaître une même appli malgré ses mises à jour.
//!
//! Beaucoup d'applis changent de dossier à chaque version :
//! - Store : `...\WindowsApps\Claude_19.28495.1.0_x64__pzs8...\app\claude.exe` ;
//! - installeurs Squirrel : `...\Discord\app-1.0.9\Discord.exe`.
//!
//! `identity` donne un nom stable (sans la version) pour comparer deux chemins,
//! et `resolve` retrouve le programme actuel quand un ancien chemin n'existe plus.

use std::path::{Path, PathBuf};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};

/// Dossier de paquet `Nom_version_arch_ressource_éditeur` → famille `Nom_éditeur`.
fn package_family(dir: &str) -> Option<String> {
    let p: Vec<&str> = dir.split('_').collect();
    (p.len() == 5 && p[1].starts_with(|c: char| c.is_ascii_digit())).then(|| format!("{}_{}", p[0], p[4]))
}

/// Dossier de version Squirrel : `app-1.0.9`.
fn is_version_dir(seg: &str) -> bool {
    seg.len() > 4 && seg.is_char_boundary(4) && seg[..4].eq_ignore_ascii_case("app-") && seg.as_bytes()[4].is_ascii_digit()
}

/// Nom stable d'un programme : son chemin en minuscules, sans numéro de version.
pub fn identity(path: &str) -> String {
    let segs: Vec<&str> = path.split(['\\', '/']).collect();
    let mut out: Vec<String> = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        if i > 0 && segs[i - 1].eq_ignore_ascii_case("WindowsApps") {
            if let Some(f) = package_family(s) {
                // La famille suffit, quel que soit le disque d'installation.
                out = vec![format!("pkg:{}", f.to_lowercase())];
                continue;
            }
        }
        out.push(if is_version_dir(s) { "app-*".into() } else { s.to_lowercase() });
    }
    out.join("\\")
}

/// L'appli `running` est-elle lancée par `target` ? Vrai si elle vit dans un
/// sous-dossier du lanceur (steam.exe → bin\cef\...\steamwebhelper.exe). Deux
/// programmes du même dossier (Word, Excel) restent des applis différentes.
pub fn launched_by(running: &str, target: &str) -> bool {
    let Some((dir, _)) = target.rsplit_once('\\') else { return false };
    // Dossiers trop généraux : racine du disque, Windows, Program Files.
    let generic = dir.matches('\\').count() < 2 || dir.starts_with("c:\\windows") || dir.ends_with("\\windowsapps");
    if generic {
        return false;
    }
    running.strip_prefix(dir).and_then(|r| r.strip_prefix('\\')).is_some_and(|r| r.contains('\\'))
}

/// Nom affiché d'une épingle, sans charger son icône.
pub fn display_name(path: &Path) -> String {
    let n = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let low = n.to_lowercase();
    match [".exe", ".lnk", ".url"].iter().find(|e| low.ends_with(*e)) {
        Some(e) => n[..n.len() - e.len()].to_string(),
        None => n,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Dossier d'installation actuel d'une famille de paquets.
fn package_dir(family: &str) -> Option<PathBuf> {
    unsafe {
        let fam = wide(family);
        let (mut count, mut len) = (0u32, 0u32);
        let _ = GetPackagesByPackageFamily(PCWSTR(fam.as_ptr()), &mut count, None, &mut len, PWSTR::null());
        if count == 0 || len == 0 {
            return None;
        }
        let mut names = vec![PWSTR::null(); count as usize];
        let mut buf = vec![0u16; len as usize];
        if GetPackagesByPackageFamily(PCWSTR(fam.as_ptr()), &mut count, Some(names.as_mut_ptr()), &mut len, PWSTR(buf.as_mut_ptr())).is_err() {
            return None;
        }
        let full = PCWSTR(names.first()?.0);
        let mut n = 0u32;
        let _ = GetPackagePathByFullName(full, &mut n, PWSTR::null());
        let mut path = vec![0u16; n as usize + 1];
        if n == 0 || GetPackagePathByFullName(full, &mut n, PWSTR(path.as_mut_ptr())).is_err() {
            return None;
        }
        let end = path.iter().position(|c| *c == 0).unwrap_or(0);
        Some(PathBuf::from(String::from_utf16_lossy(&path[..end])))
    }
}

/// Chemin actuel d'un programme dont l'ancien chemin a disparu après une mise à jour.
pub fn resolve(path: &str) -> Option<PathBuf> {
    let segs: Vec<&str> = path.split('\\').collect();
    for (i, s) in segs.iter().enumerate() {
        let rest: PathBuf = segs[i + 1..].iter().collect();
        if i > 0 && segs[i - 1].eq_ignore_ascii_case("WindowsApps") {
            if let Some(f) = package_family(s) {
                return package_dir(&f).map(|d| d.join(rest)).filter(|p| p.exists());
            }
        }
        if is_version_dir(s) {
            // La version la plus récemment installée à côté de l'ancienne.
            let parent = segs[..i].join("\\");
            return std::fs::read_dir(parent)
                .ok()?
                .flatten()
                .filter(|e| is_version_dir(&e.file_name().to_string_lossy()))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path().join(&rest))))
                .filter(|(_, p)| p.exists())
                .max_by_key(|(t, _)| *t)
                .map(|(_, p)| p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_app_after_update() {
        let old = r"C:\Program Files\WindowsApps\Claude_19.28495.1.0_x64__pzs8sxrjxfjjc\app\claude.exe";
        let new = r"C:\Program Files\WindowsApps\Claude_19.39161.1.0_x64__pzs8sxrjxfjjc\app\claude.exe";
        assert_eq!(identity(old), identity(new));
        assert_eq!(identity(r"C:\U\Discord\app-1.0.9\Discord.exe"), identity(r"c:\u\discord\app-1.0.10\discord.exe"));
        assert_ne!(identity(old), identity(r"C:\Program Files\WindowsApps\Other_1.0.0.0_x64__pzs8sxrjxfjjc\app\claude.exe"));
    }

    #[test]
    fn launcher_children() {
        let t = |r: &str, l: &str| launched_by(&identity(r), &identity(l));
        assert!(t(r"C:\Program Files (x86)\Steam\bin\cef\x\steamwebhelper.exe", r"C:\Program Files (x86)\Steam\steam.exe"));
        assert!(t(r"C:\Users\me\Discord\app-1.0.9\Discord.exe", r"C:\Users\me\Discord\Update.exe"));
        assert!(!t(r"C:\Program Files\Office\EXCEL.EXE", r"C:\Program Files\Office\WINWORD.EXE"));
        assert!(!t(r"C:\Windows\System32\notepad.exe", r"C:\Windows\explorer.exe"));
        assert!(!t(r"C:\Tools\a\b.exe", r"C:\x.exe"));
    }

    /// À lancer à la main : `FERRISDESK_PIN="C:\\..." cargo test real_pin -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_pin() {
        let pin = std::env::var("FERRISDESK_PIN").unwrap();
        let now = resolve(&pin).expect("appli introuvable");
        println!("{pin}\n -> {}", now.display());
        assert_eq!(identity(&pin), identity(&now.display().to_string()));
    }

    #[test]
    fn names() {
        assert_eq!(display_name(Path::new(r"C:\a\Steam.LNK")), "Steam");
        assert_eq!(display_name(Path::new(r"C:\a\Mon.Dossier")), "Mon.Dossier");
    }
}
