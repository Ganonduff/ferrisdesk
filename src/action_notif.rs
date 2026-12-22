//! Ce que fait un clic sur une notification, comme si on avait cliqué celle de Windows.
//!
//! L'API qui liste les notifications ne dit pas quoi faire d'un clic. Il y a deux cas :
//! - une bulle de l'icône d'une appli (près de l'horloge) : on a vu passer sa demande
//!   (trayhost.rs), et on répond à l'appli le message que Windows lui enverrait ;
//! - une vraie notification : Windows garde sa description dans une petite base locale, lue
//!   ici sans rien y écrire. On y trouve l'action, transmise à l'appli de la façon prévue.
//!
//! Sans action connue, l'appelant se contente d'ouvrir l'appli.

use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};

use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::System::Com::{CoAllowSetForegroundWindow, CoCreateInstance, CLSCTX_ALL, CLSCTX_LOCAL_SERVER};
use windows::Win32::UI::Notifications::INotificationActivationCallback;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager, IShellItem2, SHCreateItemFromParsingName, ACTIVATEOPTIONS};

use crate::notifs::{propre, Notif};
use crate::{journal, trayhost};

#[derive(PartialEq, Debug)]
struct Action {
    /// Identifiant complet de l'appli, tel que Windows le garde.
    appli: String,
    /// Texte à rendre à l'appli, ou adresse à ouvrir.
    lancement: String,
    /// `activationType="protocol"` : le lancement est une adresse (https:, ms-settings:…).
    adresse: bool,
}

/// Déclenche l'action de cette notification. Faux si on n'a pas su laquelle. (Peut attendre
/// l'appli : à appeler hors du fil de l'interface.)
pub fn declencher(n: &Notif) -> bool {
    if trayhost::cliquer_bulle(&n.titre, &n.texte) {
        return true;
    }
    let base = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft\\Windows\\Notifications\\wpndatabase.db"));
    let Some(a) = base.and_then(|b| unsafe { chercher(&b, n) }) else { return false };
    if a.adresse {
        crate::bureau::ouvrir(&a.lancement, "");
        return true;
    }
    let r = unsafe {
        match activateur(&a.appli) {
            Some(c) => prevenir(&c, &a),
            // Appli du Store : Windows la réveille lui-même avec ce texte.
            None if a.appli.contains('!') => reveiller(&a),
            None => return false,
        }
    };
    if let Err(e) = &r {
        journal::log(&format!("Notification : l'appli n'a pas pris l'action ({e})"));
    }
    r.is_ok()
}

unsafe fn prevenir(clsid: &GUID, a: &Action) -> windows::core::Result<()> {
    let appli: INotificationActivationCallback = CoCreateInstance(clsid, None, CLSCTX_LOCAL_SERVER)?;
    let _ = CoAllowSetForegroundWindow(&appli, None); // elle peut passer devant
    appli.Activate(&HSTRING::from(&a.appli), &HSTRING::from(&a.lancement), &[])
}

unsafe fn reveiller(a: &Action) -> windows::core::Result<()> {
    let m: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_ALL)?;
    let _ = CoAllowSetForegroundWindow(&m, None);
    m.ActivateApplication(&HSTRING::from(&a.appli), &HSTRING::from(&a.lancement), ACTIVATEOPTIONS(0)).map(|_| ())
}

/// L'objet que l'appli a déclaré pour recevoir les clics : dans le registre, ou sur son
/// raccourci du menu Démarrer.
unsafe fn activateur(appli: &str) -> Option<GUID> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    // Dans le registre, les « \ » d'un identifiant sont écrits « / ».
    let cle = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{}", appli.replace('\\', "/")));
    for racine in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut b = [0u16; 64];
        let mut n = std::mem::size_of_val(&b) as u32;
        if RegGetValueW(racine, &cle, windows::core::w!("CustomActivator"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n)).is_ok() {
            if let Ok(g) = windows::Win32::System::Com::CLSIDFromString(PCWSTR(b.as_ptr())) {
                return Some(g);
            }
        }
    }
    // PKEY_AppUserModel_ToastActivatorCLSID
    const CLE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 26 };
    let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{appli}")), None).ok()?;
    item.GetCLSID(&CLE).ok().filter(|g| *g != GUID::zeroed())
}

// ---------------------------------------------------------------------------
// La base de Windows, lue avec le SQLite fourni par Windows.

#[link(name = "winsqlite3", kind = "raw-dylib")]
extern "system" {
    fn sqlite3_open_v2(nom: *const c_char, db: *mut *mut c_void, drapeaux: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, n: c_int, r: *mut *mut c_void, fin: *mut *const c_char) -> c_int;
    fn sqlite3_step(r: *mut c_void) -> c_int;
    fn sqlite3_column_int64(r: *mut c_void, i: c_int) -> i64;
    fn sqlite3_column_blob(r: *mut c_void, i: c_int) -> *const u8;
    fn sqlite3_column_bytes(r: *mut c_void, i: c_int) -> c_int;
    fn sqlite3_finalize(r: *mut c_void) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
}

/// La description d'une notification : (identifiant, arrivée, appli, XML).
type Ligne = (i64, i64, String, String);

unsafe fn lire_base(base: &Path) -> Vec<Ligne> {
    const LECTURE_SEULE: c_int = 1;
    const LIGNE: c_int = 100;
    let nom: Vec<u8> = base.to_string_lossy().bytes().chain([0]).collect();
    let (mut db, mut r) = (std::ptr::null_mut(), std::ptr::null_mut());
    let mut out = Vec::new();
    if sqlite3_open_v2(nom.as_ptr() as *const c_char, &mut db, LECTURE_SEULE, std::ptr::null()) == 0 {
        sqlite3_busy_timeout(db, 400);
        let sql = c"select n.Id, n.ArrivalTime, h.PrimaryId, n.Payload from Notification n join NotificationHandler h on h.RecordId = n.HandlerId where n.Type = 'toast' order by n.ArrivalTime desc limit 300";
        if sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut r, std::ptr::null_mut()) == 0 {
            let texte = |i: c_int| {
                let p = sqlite3_column_blob(r, i);
                let n = sqlite3_column_bytes(r, i).max(0) as usize;
                if p.is_null() { String::new() } else { String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned() }
            };
            while sqlite3_step(r) == LIGNE {
                out.push((sqlite3_column_int64(r, 0), sqlite3_column_int64(r, 1), texte(2), texte(3)));
            }
            sqlite3_finalize(r);
        }
    }
    sqlite3_close(db);
    out
}

/// Retrouve l'action. Déclencher celle d'une autre notification serait pire que rien : le
/// titre doit toujours correspondre, en plus de l'identifiant ou de l'heure d'arrivée.
unsafe fn chercher(base: &Path, n: &Notif) -> Option<Action> {
    let bonne = |l: &&Ligne| (n.app_id.is_empty() || l.2.eq_ignore_ascii_case(&n.app_id)) && lire_xml(&l.3).is_some_and(|x| x.2.first() == Some(&n.titre));
    let lignes = lire_base(base);
    let l = lignes.iter().filter(bonne).find(|l| l.0 == n.id as i64).or_else(|| {
        // Moins de 3 secondes d'écart.
        lignes.iter().filter(bonne).find(|l| (l.1 - n.quand).abs() < 30_000_000)
    })?;
    let (lancement, adresse, _) = lire_xml(&l.3)?;
    (!adresse || !lancement.is_empty()).then(|| Action { appli: l.2.clone(), lancement, adresse })
}

/// (lancement, est-ce une adresse, textes)
fn lire_xml(x: &str) -> Option<(String, bool, Vec<String>)> {
    let d = XmlDocument::new().ok()?;
    d.LoadXml(&HSTRING::from(x.trim_start_matches('\u{feff}'))).ok()?;
    let racine = d.DocumentElement().ok()?;
    let attribut = |n: &str| racine.GetAttribute(&HSTRING::from(n)).map(|v| v.to_string()).unwrap_or_default();
    let textes = d.GetElementsByTagName(&HSTRING::from("text")).ok()?;
    let textes = (0..textes.Length().ok()?).filter_map(|i| textes.Item(i).and_then(|t| t.InnerText()).ok()).map(|t| propre(&t.to_string())).filter(|t| !t.is_empty()).collect();
    Some((attribut("launch"), attribut("activationType") == "protocol", textes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::core::{implement, Interface};
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Notifications::{INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA};

    #[link(name = "winsqlite3", kind = "raw-dylib")]
    extern "system" {
        fn sqlite3_exec(db: *mut c_void, sql: *const c_char, f: *const c_void, a: *const c_void, e: *mut *mut c_char) -> c_int;
    }

    fn notif(id: u32, app: &str, titre: &str, quand: i64) -> Notif {
        Notif { id, app_id: app.into(), appli: String::new(), titre: titre.into(), texte: String::new(), quand, icone: None }
    }

    /// Une base inventée, avec les mêmes tables que celle de Windows.
    #[test]
    fn action_retrouvee() {
        let f = std::env::temp_dir().join(format!("ferrisdesk-wpn-{}.db", std::process::id()));
        let nom: Vec<u8> = f.to_string_lossy().bytes().chain([0]).collect();
        let sql = c"create table NotificationHandler(RecordId integer primary key, PrimaryId text);
            create table Notification([Order] integer primary key, Id integer, HandlerId integer, Type text, Payload blob, ArrivalTime int64);
            insert into NotificationHandler values (1,'Demo.Orbit'),(2,'Demo.Harbor_x!App');
            insert into Notification values
             (1, 7, 1, 'toast', cast('<toast launch=\"maj=2&amp;page=notes\"><visual><binding template=\"ToastGeneric\"><text>Mise à  jour prête</text><text>Orbit 2</text></binding></visual></toast>' as blob), 1000000000),
             (2, 8, 1, 'toast', cast('<toast launch=\"https://exemple.test/a\" activationType=\"protocol\"><visual><binding><text>Un lien</text></binding></visual></toast>' as blob), 2000000000),
             (3, 9, 2, 'toast', cast('<toast><visual><binding><text>Sans action</text></binding></visual></toast>' as blob), 3000000000),
             (4, 10, 1, 'tile', cast('<tile/>' as blob), 4000000000);";
        unsafe {
            let mut db = std::ptr::null_mut();
            assert_eq!(sqlite3_open_v2(nom.as_ptr() as *const c_char, &mut db, 6, std::ptr::null()), 0);
            assert_eq!(sqlite3_exec(db, sql.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 0);
            sqlite3_close(db);
            assert_eq!(lire_base(&f).len(), 3);
            let a = |l: &str, adresse| Some(Action { appli: "Demo.Orbit".into(), lancement: l.into(), adresse });
            assert_eq!(chercher(&f, &notif(7, "demo.orbit", "Mise à jour prête", 0)), a("maj=2&page=notes", false));
            assert_eq!(chercher(&f, &notif(8, "", "Un lien", 0)), a("https://exemple.test/a", true));
            // Autre identifiant, mais même titre au même moment.
            assert_eq!(chercher(&f, &notif(99, "Demo.Orbit", "Mise à jour prête", 1_010_000_000)), a("maj=2&page=notes", false));
            // Jamais l'action d'une autre : titre, appli ou moment différents.
            assert_eq!(chercher(&f, &notif(7, "Demo.Orbit", "Autre titre", 1_000_000_000)), None);
            assert_eq!(chercher(&f, &notif(7, "Demo.Vinyl", "Mise à jour prête", 1_000_000_000)), None);
            assert_eq!(chercher(&f, &notif(99, "Demo.Orbit", "Mise à jour prête", 9_000_000_000)), None);
            assert_eq!(chercher(&f, &notif(9, "", "Sans action", 0)).unwrap().lancement, "");
        }
        let _ = std::fs::remove_file(&f);
    }

    static RECU: Mutex<Option<(String, String)>> = Mutex::new(None);

    #[implement(INotificationActivationCallback)]
    struct FausseAppli;
    impl INotificationActivationCallback_Impl for FausseAppli_Impl {
        fn Activate(&self, a: &PCWSTR, l: &PCWSTR, _: *const NOTIFICATION_USER_INPUT_DATA, _: u32) -> windows::core::Result<()> {
            *RECU.lock().unwrap() = Some(unsafe { (a.to_string().unwrap(), l.to_string().unwrap()) });
            Ok(())
        }
    }

    #[implement(IClassFactory)]
    struct Fabrique;
    impl IClassFactory_Impl for Fabrique_Impl {
        fn CreateInstance(&self, _: Option<&windows::core::IUnknown>, iid: *const GUID, sortie: *mut *mut c_void) -> windows::core::Result<()> {
            let a: INotificationActivationCallback = FausseAppli.into();
            unsafe { a.query(iid, sortie).ok() }
        }
        fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
            Ok(())
        }
    }

    /// Une fausse appli déclarée à Windows reçoit bien le texte de l'action.
    #[test]
    fn appli_prevenue() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let clsid = GUID::new().unwrap();
            let f: IClassFactory = Fabrique.into();
            let jeton = CoRegisterClassObject(&clsid, &f, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE).unwrap();
            prevenir(&clsid, &Action { appli: "Demo.Orbit".into(), lancement: "maj=2".into(), adresse: false }).unwrap();
            assert_eq!(RECU.lock().unwrap().take(), Some(("Demo.Orbit".into(), "maj=2".into())));
            let _ = CoRevokeClassObject(jeton);
        }
    }

    /// La vraie base s'ouvre-t-elle, et combien de notifications y sont lisibles ? (Sans
    /// rien afficher de leur contenu.) `cargo test base_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn base_reelle() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let b = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Microsoft\\Windows\\Notifications\\wpndatabase.db");
            let l = lire_base(&b);
            println!("{} notification(s), {} lisible(s), {} avec un activateur", l.len(), l.iter().filter(|l| lire_xml(&l.3).is_some()).count(), l.iter().filter(|l| activateur(&l.2).is_some()).count());
            for a in ["Microsoft.Office.OUTLOOK.EXE.16", "Windows.SystemToast.WindowsUpdate.Notification", "n'existe pas"] {
                println!("{a} : {:?}", activateur(a));
            }
            assert!(activateur("n'existe pas").is_none());
        }
    }
}
