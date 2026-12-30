//! Ouvrir des fichiers avec l'appli du dock sur laquelle on les a lâchés.
//!
//! Un programme ou son raccourci reçoit leurs chemins, comme quand on lâche des fichiers sur
//! son icône dans l'Explorateur. Une appli du Store n'a pas de ligne de commande : on passe par
//! la liste « Ouvrir avec » de Windows, qui dit aussi quels genres de fichiers elle accepte.

use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{IAssocHandler, IObjectWithAppUserModelID, SHAssocEnumHandlers, ASSOC_FILTER_NONE};

use crate::{appid, bureau, journal, stash};

#[derive(Clone, Debug, PartialEq)]
pub enum Moyen {
    /// Programme ou raccourci à lancer avec les chemins.
    Programme(PathBuf),
    /// Début de l'identifiant d'une appli du Store (« famille!appli », ou « famille! »).
    Store(String),
}

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Une appli, un raccourci ou un lien : on le lâche sur le dock pour l'y garder.
fn a_garder(p: &Path) -> bool {
    ["exe", "lnk", "url", "appref-ms"].contains(&ext(p).as_str())
}

/// L'identifiant cherché, si l'appli vient du Store.
fn id_store(cle: &str, chemin: &str) -> Option<String> {
    if let Some(id) = crate::dock::appli_store(chemin) {
        return Some(id.to_string());
    }
    if let Some(id) = cle.strip_prefix("uwp:") {
        return Some(id.to_string());
    }
    // Programme d'un paquet : « pkg:famille\\… ».
    let i = appid::identity(chemin);
    Some(format!("{}!", i.strip_prefix("pkg:")?.split('\\').next()?))
}

/// Comment ouvrir ces fichiers avec cette appli du dock, si elle le peut. `cible` donne le
/// programme d'un raccourci.
pub fn moyen(cle: &str, chemin: &Path, fichiers: &[PathBuf], cible: impl Fn(&Path) -> Option<String>) -> Option<Moyen> {
    if fichiers.is_empty() || fichiers.iter().any(|f| a_garder(f)) || cle.starts_with("pwa:") {
        return None;
    }
    let texte = chemin.to_string_lossy();
    if let Some(id) = id_store(cle, &texte) {
        if id.contains('!') && fichiers.iter().all(|f| !f.is_dir()) {
            let mut genres: Vec<String> = fichiers.iter().map(|f| ext(f)).collect();
            genres.sort();
            genres.dedup();
            if genres.iter().all(|e| gestionnaire(e, &id).is_some()) {
                return Some(Moyen::Store(id));
            }
        }
        // (Un programme d'un paquet peut quand même se lancer avec un fichier.)
        if !texte.contains("\\WindowsApps\\") {
            return None;
        }
    }
    let programme = match ext(chemin).as_str() {
        "exe" => texte.to_lowercase(),
        "lnk" => cible(chemin)?.to_lowercase(),
        _ => return None, // un document gardé dans le dock
    };
    // L'Explorateur ouvrirait le fichier avec une autre appli.
    let ok = programme.ends_with(".exe") && !["\\explorer.exe", "\\applicationframehost.exe"].iter().any(|e| programme.ends_with(e));
    ok.then(|| Moyen::Programme(chemin.to_path_buf()))
}

/// L'appli `id` dans la liste « Ouvrir avec » de ce genre de fichiers.
fn gestionnaire(ext: &str, id: &str) -> Option<IAssocHandler> {
    if ext.is_empty() {
        return None;
    }
    let id = id.to_lowercase();
    unsafe {
        let liste = SHAssocEnumHandlers(&HSTRING::from(format!(".{ext}")), ASSOC_FILTER_NONE).ok()?;
        loop {
            let mut un = [None];
            let mut n = 0;
            liste.Next(&mut un, Some(&mut n)).ok()?;
            let h: IAssocHandler = un[0].take().filter(|_| n == 1)?;
            let Ok(nom) = h.cast::<IObjectWithAppUserModelID>().and_then(|o| o.GetAppID()) else { continue };
            let lui = nom.to_string().unwrap_or_default().to_lowercase();
            CoTaskMemFree(Some(nom.0 as *const _));
            if lui == id || (id.ends_with('!') && lui.starts_with(&id)) {
                return Some(h);
            }
        }
    }
}

/// Les chemins entre guillemets. Une barre finale (« D:\ ») est doublée, sinon elle
/// avalerait le guillemet. Coupé en plusieurs lignes si Windows ne peut pas tout passer d'un coup.
fn lignes(fichiers: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for f in fichiers {
        let t = f.to_string_lossy();
        let fin = if t.ends_with('\\') { "\\" } else { "" };
        let mot = format!("\"{t}{fin}\"");
        match v.last_mut().filter(|l| l.len() + mot.len() < 8000) {
            Some(l) => {
                l.push(' ');
                l.push_str(&mot);
            }
            None => v.push(mot),
        }
    }
    v
}

pub fn ouvrir(moyen: Moyen, fichiers: Vec<PathBuf>) {
    match moyen {
        Moyen::Programme(p) => lignes(&fichiers).iter().for_each(|l| bureau::ouvrir(&p.to_string_lossy(), l)),
        Moyen::Store(id) => {
            use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            std::thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let mut genres: Vec<(String, Vec<PathBuf>)> = Vec::new();
                for f in fichiers {
                    let e = ext(&f);
                    match genres.iter_mut().find(|g| g.0 == e) {
                        Some(g) => g.1.push(f),
                        None => genres.push((e, vec![f])),
                    }
                }
                for (e, v) in genres {
                    let r = gestionnaire(&e, &id).zip(stash::donnees(&v)).map(|(h, d)| h.Invoke(&d));
                    if !matches!(r, Some(Ok(()))) {
                        journal::log(&format!("Dock : fichier .{e} non ouvert avec l'appli visée ({r:?})"));
                    }
                }
                CoUninitialize();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choix() {
        let m = |cle: &str, chemin: &str, f: &str, cible: Option<&str>| moyen(cle, Path::new(chemin), &[PathBuf::from(f)], |_| cible.map(str::to_string));
        let p = |c: &str| Some(Moyen::Programme(PathBuf::from(c)));
        assert_eq!(m("x", "C:\\A\\a.exe", "C:\\n.txt", None), p("C:\\A\\a.exe"));
        assert_eq!(m("x", "C:\\A.lnk", "C:\\n.txt", Some("C:\\A\\a.EXE")), p("C:\\A.lnk"));
        // Un raccourci ou un programme se garde ; l'Explorateur, un document et une appli web n'ouvrent rien.
        assert_eq!(m("x", "C:\\A\\a.exe", "C:\\n.lnk", None), None);
        assert_eq!(m("x", "C:\\A\\a.exe", "C:\\n.EXE", None), None);
        assert_eq!(m("x", "C:\\Windows\\explorer.exe", "C:\\n.txt", None), None);
        assert_eq!(m("x", "C:\\E.lnk", "C:\\n.txt", None), None);
        assert_eq!(m("x", "C:\\E.lnk", "C:\\n.txt", Some("C:\\doc.pdf")), None);
        assert_eq!(m("x", "C:\\doc.pdf", "C:\\n.txt", None), None);
        assert_eq!(m("pwa:a", "C:\\A\\chrome.exe", "C:\\n.txt", None), None);
        assert_eq!(id_store("k", "C:\\Program Files\\WindowsApps\\Nom_1.2.0.0_x64__abc\\a.exe").as_deref(), Some("nom_abc!"));
        assert_eq!(id_store("uwp:Nom_abc!App", "C:\\x\\ApplicationFrameHost.exe").as_deref(), Some("Nom_abc!App"));
        assert_eq!(id_store("k", "C:\\A\\a.exe"), None);
    }

    #[test]
    fn guillemets() {
        let v = |f: &[&str]| lignes(&f.iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(v(&["C:\\a b.txt", "D:\\"]), ["\"C:\\a b.txt\" \"D:\\\\\""]);
        let long = format!("C:\\{}", "x".repeat(200));
        let l = v(&vec![long.as_str(); 100]);
        assert!(l.len() > 1 && l.iter().all(|l| l.len() < 8000));
        assert_eq!(l.iter().map(|l| l.matches("\" \"").count() + 1).sum::<usize>(), 100);
    }

    /// Les applis de Windows qui acceptent un texte ou une image (n'ouvre rien) :
    /// `cargo test ouvrir_avec_store -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn ouvrir_avec_store() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        for (e, id) in [("txt", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!"), ("png", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App"), ("png", "Microsoft.Paint_8wekyb3d8bbwe!"), ("png", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), ("txt", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App")] {
            let t = std::time::Instant::now();
            println!("{e} avec {id} : {} ({} ms)", gestionnaire(e, id).is_some(), t.elapsed().as_millis());
        }
    }

    /// Un programme sans fenêtre, son raccourci (qui a déjà ses propres options), et deux
    /// fichiers, par l'Explorateur : `FERRISDESK_TEMOIN=temoin.exe cargo test ouvrir_avec_reel -- --ignored`
    #[test]
    #[ignore]
    fn ouvrir_avec_reel() {
        use windows::core::Interface;
        use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let temoin = PathBuf::from(std::env::var("FERRISDESK_TEMOIN").unwrap());
        let d = std::env::temp_dir().join("ferrisdesk ouvrir avec");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("temoin un.exe");
        std::fs::copy(&temoin, &exe).unwrap();
        let lnk = d.join("raccourci.lnk");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            l.SetPath(&HSTRING::from(exe.as_path())).unwrap();
            l.SetArguments(&HSTRING::from("--deja")).unwrap();
            l.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(lnk.as_path()), true).unwrap();
        }
        let f = vec![d.join("été 1.txt"), PathBuf::from("C:\\")];
        f[..1].iter().for_each(|f| std::fs::write(f, "").unwrap());
        let recu = d.join("recu.txt");
        for (cible, avant) in [(&exe, ""), (&lnk, "--deja|")] {
            let _ = std::fs::remove_file(&recu);
            let m = moyen("x", cible, &f, |_| Some(exe.display().to_string())).unwrap();
            ouvrir(m, f.clone());
            let t = std::time::Instant::now();
            while !recu.exists() && t.elapsed().as_secs() < 10 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(std::fs::read_to_string(&recu).unwrap(), format!("{avant}{}|C:\\", f[0].display()));
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
