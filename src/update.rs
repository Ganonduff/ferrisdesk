//! Mise à jour : cherche la dernière release publiée sur GitHub et l'installe.
//!
//! - `verifier` interroge l'API des releases (un seul petit fichier JSON), compare la
//!   version du tag avec celle du programme et retient le résultat (`etat`) ;
//! - `installer` télécharge `ferrisdesk.exe` et sa somme `ferrisdesk.exe.sha256`
//!   (deux fichiers joints à la release), vérifie la somme, remplace l'exe puis
//!   relance le programme. Windows laisse renommer un exe en cours d'exécution :
//!   l'ancien devient `ferrisdesk.old`, supprimé au démarrage suivant ;
//! - rien n'est installé sans un clic (ou l'option `--mettre-a-jour` en ligne de commande).
//!
//! La somme SHA-256 protège d'un téléchargement abîmé, pas d'un compte GitHub piraté :
//! seule une signature de code protégerait de cela.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};

use crate::i18n::tr;
use crate::journal;

/// Le résultat d'une recherche est prêt : `wparam` 0 = simple changement d'état,
/// 1 = une version est disponible (à annoncer), 2 = installée (il faut redémarrer).
pub const WM_MAJ: u32 = WM_APP + 70;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEPOT: &str = "Ganonduff/ferrisdesk";
const NOM_EXE: &str = "ferrisdesk.exe";
/// Entre deux recherches automatiques.
const INTERVALLE: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub exe_url: String,
    pub sha_url: String,
    pub page: String,
}

impl Release {
    /// Les deux fichiers nécessaires sont-ils joints à la release ?
    pub fn installable(&self) -> bool {
        !self.exe_url.is_empty() && !self.sha_url.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Etat {
    Inconnu,
    Verification,
    AJour,
    Disponible(Release),
    Telechargement,
    Installee(String),
    Erreur(String),
}

static ETAT: Mutex<Etat> = Mutex::new(Etat::Inconnu);
static DERNIERE: Mutex<Option<Instant>> = Mutex::new(None);
/// Option `--mettre-a-jour` : installe sans attendre un clic.
static AUTO_INSTALLER: AtomicBool = AtomicBool::new(false);

pub fn etat() -> Etat {
    ETAT.lock().map(|e| e.clone()).unwrap_or(Etat::Inconnu)
}

fn set_etat(e: Etat) {
    if let Ok(mut g) = ETAT.lock() {
        *g = e;
    }
}

pub fn installer_automatiquement() {
    AUTO_INSTALLER.store(true, Ordering::Relaxed);
}

fn url_api() -> String {
    // (Pour les essais : une adresse de remplacement, sans toucher à GitHub.)
    std::env::var("FERRISDESK_MAJ_URL").unwrap_or_else(|_| format!("https://api.github.com/repos/{DEPOT}/releases/latest"))
}

// ---------------------------------------------------------------------------
// Lecture de la réponse de GitHub

#[derive(Deserialize)]
struct Gh {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// « v0.2.1 » → (0, 2, 1). Un suffixe (« -beta ») est ignoré.
pub fn version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+']).next()?;
    let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next().unwrap_or(Some(0))?, it.next().unwrap_or(Some(0))?))
}

/// `Ok(None)` : à jour. `Ok(Some(r))` : une version plus récente que `courante` existe.
pub fn analyser(json: &str, courante: &str) -> Result<Option<Release>, String> {
    let g: Gh = serde_json::from_str(json).map_err(|_| tr("Réponse de GitHub illisible", "Unreadable answer from GitHub").to_string())?;
    if g.draft || g.prerelease {
        return Ok(None);
    }
    let (Some(nouvelle), Some(actuelle)) = (version(&g.tag_name), version(courante)) else {
        return Err(tr("Numéro de version illisible", "Unreadable version number").to_string());
    };
    if nouvelle <= actuelle {
        return Ok(None);
    }
    let sha = format!("{NOM_EXE}.sha256");
    let asset = |nom: &str| g.assets.iter().find(|a| a.name.eq_ignore_ascii_case(nom)).map(|a| a.browser_download_url.clone()).unwrap_or_default();
    Ok(Some(Release {
        version: g.tag_name.trim().trim_start_matches(['v', 'V']).to_string(),
        exe_url: asset(NOM_EXE),
        sha_url: asset(&sha),
        page: if g.html_url.is_empty() { format!("https://github.com/{DEPOT}/releases/latest") } else { g.html_url },
    }))
}

// ---------------------------------------------------------------------------
// Réseau

fn client() -> Option<windows::Web::Http::HttpClient> {
    let c = windows::Web::Http::HttpClient::new().ok()?;
    // GitHub refuse les requêtes sans nom de programme.
    let _ = c.DefaultRequestHeaders().ok()?.TryAppendWithoutValidation(&HSTRING::from("User-Agent"), &HSTRING::from(format!("Ferrisdesk/{VERSION}")));
    Some(c)
}

fn telecharger_texte(url: &str) -> Option<String> {
    let uri = windows::Foundation::Uri::CreateUri(&HSTRING::from(url)).ok()?;
    client()?.GetStringAsync(&uri).ok()?.get().ok().map(|s| s.to_string())
}

fn telecharger_octets(url: &str) -> Option<Vec<u8>> {
    use windows::Storage::Streams::DataReader;
    let uri = windows::Foundation::Uri::CreateUri(&HSTRING::from(url)).ok()?;
    let buf = client()?.GetBufferAsync(&uri).ok()?.get().ok()?;
    let mut v = vec![0u8; buf.Length().ok()? as usize];
    DataReader::FromBuffer(&buf).ok()?.ReadBytes(&mut v).ok()?;
    Some(v)
}

fn com_init() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
}

fn prevenir(h: isize, wp: usize) {
    unsafe {
        let _ = PostMessageW(HWND(h as *mut _), WM_MAJ, WPARAM(wp), LPARAM(0));
    }
}

// ---------------------------------------------------------------------------
// Recherche et installation

/// Cherche une nouvelle version. `auto` : recherche de fond (espacée de 6 h, et la
/// nouvelle version est annoncée) ; sinon l'utilisateur a cliqué.
pub fn verifier(notify: HWND, auto: bool) {
    // Le Store s'en charge.
    if crate::magasin::oui() || matches!(etat(), Etat::Verification | Etat::Telechargement) {
        return;
    }
    if let Ok(mut d) = DERNIERE.lock() {
        if auto && d.is_some_and(|t| t.elapsed() < INTERVALLE) {
            return;
        }
        *d = Some(Instant::now());
    }
    set_etat(Etat::Verification);
    let h = notify.0 as isize;
    prevenir(h, 0);
    std::thread::spawn(move || {
        com_init();
        let nouveau = match telecharger_texte(&url_api()) {
            None => Etat::Erreur(tr("Impossible de joindre GitHub", "Could not reach GitHub").to_string()),
            Some(t) => match analyser(&t, VERSION) {
                Ok(None) => Etat::AJour,
                Ok(Some(r)) => Etat::Disponible(r),
                Err(m) => Etat::Erreur(m),
            },
        };
        journal::log(&format!("Mise à jour : {nouveau:?}"));
        let dispo = matches!(&nouveau, Etat::Disponible(_));
        set_etat(nouveau);
        prevenir(h, usize::from(dispo));
        if dispo && AUTO_INSTALLER.load(Ordering::Relaxed) {
            installer(HWND(h as *mut _));
        }
    });
}

/// Installe la version trouvée par `verifier`, puis demande le redémarrage.
pub fn installer(notify: HWND) {
    let Etat::Disponible(r) = etat() else { return };
    if !r.installable() {
        ouvrir_page();
        return;
    }
    set_etat(Etat::Telechargement);
    let h = notify.0 as isize;
    prevenir(h, 0);
    std::thread::spawn(move || {
        com_init();
        match telecharger_et_installer(&r) {
            Ok(()) => {
                journal::log(&format!("Mise à jour {} installée : redémarrage", r.version));
                set_etat(Etat::Installee(r.version.clone()));
                prevenir(h, 2);
            }
            Err(m) => {
                journal::log(&format!("Mise à jour échouée : {m}"));
                set_etat(Etat::Erreur(m));
                prevenir(h, 0);
            }
        }
    });
}

fn telecharger_et_installer(r: &Release) -> Result<(), String> {
    let echec = || tr("Téléchargement impossible", "Download failed").to_string();
    let somme = telecharger_texte(&r.sha_url).ok_or_else(echec)?;
    let attendue = somme.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if attendue.len() != 64 || !attendue.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(tr("Somme de contrôle illisible", "Unreadable checksum").to_string());
    }
    let octets = telecharger_octets(&r.exe_url).ok_or_else(echec)?;
    if octets.len() < 100_000 || &octets[..2] != b"MZ" {
        return Err(tr("Le fichier téléchargé n'est pas un programme", "The downloaded file is not a program").to_string());
    }
    if hex(&sha256(&octets)) != attendue {
        return Err(tr("Somme de contrôle incorrecte : fichier refusé", "Checksum mismatch: file rejected").to_string());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    remplacer(&exe, &octets)?;
    relancer(&exe)
}

fn avec_extension(exe: &Path, ext: &str) -> PathBuf {
    exe.with_extension(ext)
}

/// Met `octets` à la place de `exe` (qui peut être en cours d'exécution). L'ancien
/// fichier reste sous le nom `.old` ; en cas d'échec, tout est remis comme avant.
pub fn remplacer(exe: &Path, octets: &[u8]) -> Result<(), String> {
    let (nouveau, ancien) = (avec_extension(exe, "new"), avec_extension(exe, "old"));
    let dossier_ko = || tr("Impossible d'écrire dans le dossier du programme", "Cannot write to the program folder");
    std::fs::write(&nouveau, octets).map_err(|_| dossier_ko().to_string())?;
    let _ = std::fs::remove_file(&ancien);
    if std::fs::rename(exe, &ancien).is_err() {
        let _ = std::fs::remove_file(&nouveau);
        return Err(dossier_ko().to_string());
    }
    if std::fs::rename(&nouveau, exe).is_err() {
        let _ = std::fs::rename(&ancien, exe);
        let _ = std::fs::remove_file(&nouveau);
        return Err(dossier_ko().to_string());
    }
    Ok(())
}

fn relancer(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    std::process::Command::new(exe)
        .arg("--apres-maj")
        .arg(std::process::id().to_string())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Ferme Ferrisdesk et le relance (sans repasser par le bureau d'avant).
pub fn redemarrer(main: HWND) -> Result<(), String> {
    relancer(&std::env::current_exe().map_err(|e| e.to_string())?)?;
    prevenir(main.0 as isize, 2);
    Ok(())
}

/// Au démarrage après une mise à jour : attend que l'ancien programme ait fini de
/// quitter (il garde l'instance unique), pour prendre sa place.
pub fn attendre_ancien(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 20_000);
            let _ = CloseHandle(h);
        }
    }
}

/// Supprime les restes d'une mise à jour précédente.
pub fn nettoyer() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(avec_extension(&exe, "old"));
        let _ = std::fs::remove_file(avec_extension(&exe, "new"));
    }
}

/// Ouvre la page de la dernière release dans le navigateur.
pub fn ouvrir_page() {
    let url = match etat() {
        Etat::Disponible(r) => r.page,
        _ => format!("https://github.com/{DEPOT}/releases/latest"),
    };
    let w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(HWND::default(), w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

// ---------------------------------------------------------------------------
// SHA-256 (petite version maison : évite une dépendance de plus)

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut m = Vec::with_capacity(data.len() + 72);
    m.extend_from_slice(data);
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for bloc in m.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([bloc[4 * i], bloc[4 * i + 1], bloc[4 * i + 2], bloc[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_valeurs_connues() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // Plus d'un bloc de 64 octets.
        assert_eq!(hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
    }

    #[test]
    fn versions() {
        assert!(version("v0.2.10") > version("0.2.9"));
        assert_eq!(version("v0.2.1"), Some((0, 2, 1)));
        assert_eq!(version("1.4"), Some((1, 4, 0)));
        assert_eq!(version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(version("abc"), None);
        assert!(version("0.10.0") > version("0.9.9"));
    }

    fn json(tag: &str, extra: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","html_url":"https://github.com/x/y/releases/tag/{tag}","draft":false,"prerelease":false,
            "assets":[{{"name":"ferrisdesk-{tag}.zip","browser_download_url":"https://x/zip"}}{extra}]}}"#
        )
    }

    #[test]
    fn release_plus_recente_avec_fichiers() {
        let extra = r#",{"name":"ferrisdesk.exe","browser_download_url":"https://x/exe"},{"name":"ferrisdesk.exe.sha256","browser_download_url":"https://x/sha"}"#;
        let r = analyser(&json("v0.2.0", extra), "0.1.0").unwrap().unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(r.installable());
        assert_eq!(r.exe_url, "https://x/exe");
        assert_eq!(r.sha_url, "https://x/sha");
    }

    #[test]
    fn release_sans_fichiers_joints_n_est_pas_installable() {
        let r = analyser(&json("v0.2.0", ""), "0.1.0").unwrap().unwrap();
        assert!(!r.installable());
    }

    #[test]
    fn a_jour_ou_plus_ancienne() {
        assert_eq!(analyser(&json("v0.1.0", ""), "0.1.0").unwrap(), None);
        assert_eq!(analyser(&json("v0.0.9", ""), "0.1.0").unwrap(), None);
    }

    #[test]
    fn brouillon_et_pre_release_ignores() {
        let j = r#"{"tag_name":"v9.0.0","draft":false,"prerelease":true,"assets":[]}"#;
        assert_eq!(analyser(j, "0.1.0").unwrap(), None);
        assert!(analyser("pas du json", "0.1.0").is_err());
    }

    #[test]
    fn remplacement_de_l_exe() {
        let d = std::env::temp_dir().join(format!("fd_test_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("ferrisdesk.exe");
        std::fs::write(&exe, b"ancien").unwrap();
        remplacer(&exe, b"nouveau").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"nouveau");
        assert_eq!(std::fs::read(exe.with_extension("old")).unwrap(), b"ancien");
        assert!(!exe.with_extension("new").exists());
        // Un deuxième remplacement écrase l'ancien « .old ».
        remplacer(&exe, b"encore").unwrap();
        assert_eq!(std::fs::read(exe.with_extension("old")).unwrap(), b"nouveau");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Appelle vraiment GitHub : `cargo test -- --ignored mise_a_jour_reelle`
    #[test]
    #[ignore]
    fn mise_a_jour_reelle() {
        let t = telecharger_texte(&url_api()).expect("GitHub injoignable");
        let r = analyser(&t, VERSION);
        println!("{r:?}");
        assert!(r.is_ok());
    }
}
