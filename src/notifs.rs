//! Les notifications de Windows (messages, mails, rappels…), lues pour l'îlot.
//!
//! Elles viennent de l'API officielle `UserNotificationListener`. Windows ne prévient pas
//! les programmes sans paquet (Store) quand il en arrive une : un fil relit donc la liste
//! toutes les 2 secondes. Rien n'est écrit sur le disque ni dans le journal.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::core::Interface;
use windows::UI::Notifications::Management::{UserNotificationListener as Ecoute, UserNotificationListenerAccessStatus as Acces};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::i18n::tr;
use crate::render::Image;
use crate::{config, stash};

#[derive(Clone)]
pub struct Notif {
    pub id: u32,
    /// Identifiant de l'appli (AppUserModelID), vide si Windows ne le donne pas.
    pub app_id: String,
    pub appli: String,
    pub titre: String,
    pub texte: String,
    /// Arrivée, en centaines de nanosecondes depuis 1601 (UTC).
    pub quand: i64,
    pub icone: Option<Arc<Image>>,
}

#[derive(Default)]
struct Etat {
    /// De la plus récente à la plus ancienne.
    liste: Vec<Notif>,
    vues: HashSet<u32>,
    refuse: bool,
}

enum Cmd {
    Retirer(Vec<u32>),
}

fn etat() -> &'static Mutex<Etat> {
    static E: OnceLock<Mutex<Etat>> = OnceLock::new();
    E.get_or_init(Default::default)
}

fn canal() -> &'static Mutex<Option<Sender<Cmd>>> {
    static C: OnceLock<Mutex<Option<Sender<Cmd>>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

static FENETRE: AtomicIsize = AtomicIsize::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);

pub fn liste() -> Vec<Notif> {
    etat().lock().map(|e| e.liste.clone()).unwrap_or_default()
}

/// Nombre de notifications, et s'il y en a que l'îlot n'a pas encore montrées.
pub fn compte() -> (usize, bool) {
    etat().lock().map(|e| (e.liste.len(), e.liste.iter().any(|n| !e.vues.contains(&n.id)))).unwrap_or_default()
}

/// Windows refuse-t-il l'accès aux notifications (réglage de confidentialité) ?
pub fn refuse() -> bool {
    etat().lock().is_ok_and(|e| e.refuse)
}

pub fn marquer_vues() {
    if let Ok(mut e) = etat().lock() {
        e.vues = e.liste.iter().map(|n| n.id).collect();
    }
}

fn envoyer(c: Cmd) {
    if let Some(s) = canal().lock().ok().and_then(|c| c.clone()) {
        let _ = s.send(c);
    }
}

/// Retire une notification, de l'îlot et du centre de notifications de Windows.
pub fn retirer(id: u32) {
    if let Ok(mut e) = etat().lock() {
        e.liste.retain(|n| n.id != id);
    }
    envoyer(Cmd::Retirer(vec![id]));
}

/// Relit la liste tout de suite (une bulle vient d'apparaître), sans rien retirer.
pub fn relire() {
    envoyer(Cmd::Retirer(Vec::new()));
}

pub fn tout_retirer() {
    // Une à une : celle qui arriverait à l'instant, jamais montrée, n'est pas effacée.
    let ids = etat().lock().map(|mut e| e.liste.drain(..).map(|n| n.id).collect()).unwrap_or_default();
    envoyer(Cmd::Retirer(ids));
}

/// Fait ce que ferait un clic sur la notification de Windows (ou, sans action connue, ouvre
/// l'appli qui l'a envoyée), puis la retire.
pub fn ouvrir(id: u32) {
    let Some(n) = liste().into_iter().find(|n| n.id == id) else { return };
    unsafe {
        // Le clic nous donne le droit de passer devant : on le cède à l'appli.
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let faite = crate::action_notif::declencher(&n);
        if !faite && stash::appli_existe(&n.app_id) {
            crate::extras::run(&format!("shell:AppsFolder\\{}", n.app_id));
        } else if !faite {
            return;
        }
        retirer(id);
    });
}

impl Notif {
    /// « 14:05 » aujourd'hui, « 12/03 » les autres jours.
    pub fn heure(&self) -> String {
        let local = |t: i64| unsafe {
            let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
            let (mut utc, mut loc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
            let _ = FileTimeToSystemTime(&ft, &mut utc);
            let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc);
            loc
        };
        let (t, m) = (local(self.quand), local(maintenant()));
        if (t.wYear, t.wMonth, t.wDay) == (m.wYear, m.wMonth, m.wDay) {
            format!("{:02}:{:02}", t.wHour, t.wMinute)
        } else if tr("fr", "en") == "fr" {
            format!("{:02}/{:02}", t.wDay, t.wMonth)
        } else {
            format!("{:02}/{:02}", t.wMonth, t.wDay)
        }
    }
}

fn maintenant() -> i64 {
    let f = unsafe { GetSystemTimeAsFileTime() };
    (f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64
}

/// Lance la lecture (une seule fois). `fenetre` reçoit `msg` quand la liste change ;
/// wparam = identifiant de la notification qui vient d'arriver, ou 0.
pub fn start(fenetre: HWND, msg: u32) {
    FENETRE.store(fenetre.0 as isize, Ordering::Relaxed);
    MESSAGE.store(msg, Ordering::Relaxed);
    let Ok(mut c) = canal().lock() else { return };
    if c.is_some() {
        return;
    }
    let (tx, rx) = channel();
    *c = Some(tx);
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        boucle(rx);
    });
}

fn prevenir(nouvelle: u32) {
    let h = HWND(FENETRE.load(Ordering::Relaxed) as *mut _);
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(h, MESSAGE.load(Ordering::Relaxed), WPARAM(nouvelle as usize), LPARAM(0));
        }
    }
}

fn boucle(rx: Receiver<Cmd>) {
    let mut icones = HashMap::new();
    let mut premiere = true;
    let mut demande = false;
    loop {
        let c = config::get();
        if c.ilot && c.ilot_notifs {
            if let Ok(l) = Ecoute::Current() {
                let mut acces = l.GetAccessStatus().unwrap_or(Acces::Denied);
                if acces == Acces::Unspecified && !demande {
                    demande = true;
                    acces = l.RequestAccessAsync().and_then(|o| o.get()).unwrap_or(acces);
                }
                relever(&l, acces != Acces::Allowed, &mut icones, &mut premiere);
            }
        }
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Cmd::Retirer(ids)) => {
                let Ok(l) = Ecoute::Current() else { continue };
                for id in ids {
                    let _ = l.RemoveNotification(id);
                }
                // Le temps que Windows l'enlève vraiment de sa liste.
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
    }
}

fn relever(l: &Ecoute, refuse: bool, icones: &mut HashMap<String, Option<Arc<Image>>>, premiere: &mut bool) {
    let lues = if refuse { None } else { l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.get()).ok() };
    if lues.is_none() && !refuse {
        return; // lecture ratée cette fois : on garde la liste
    }
    let avant = liste();
    let mut neuves: Vec<Notif> = Vec::new();
    for u in lues.into_iter().flatten() {
        let Ok(id) = u.Id() else { continue };
        match avant.iter().find(|n| n.id == id) {
            Some(n) => neuves.push(n.clone()),
            None => neuves.extend(lire(&u, id, icones)),
        }
    }
    neuves.sort_by_key(|n| std::cmp::Reverse(n.quand));
    let recente = neuves.iter().find(|n| !avant.iter().any(|a| a.id == n.id) && maintenant() - n.quand < 60 * 10_000_000).map(|n| n.id);
    let Ok(mut e) = etat().lock() else { return };
    let change = e.refuse != refuse || neuves.len() != avant.len() || neuves.iter().zip(&avant).any(|(a, b)| a.id != b.id);
    if *premiere {
        // Celles d'avant le démarrage ne sont pas « nouvelles ».
        e.vues = neuves.iter().map(|n| n.id).collect();
    }
    e.vues.retain(|id| neuves.iter().any(|n| n.id == *id));
    e.refuse = refuse;
    e.liste = neuves;
    drop(e);
    if change {
        prevenir(if *premiere { 0 } else { recente.unwrap_or(0) });
    }
    *premiere = false;
}

fn lire(u: &UserNotification, id: u32, icones: &mut HashMap<String, Option<Arc<Image>>>) -> Option<Notif> {
    let visuel = u.Notification().ok()?.Visual().ok()?;
    let textes: Vec<String> = KnownNotificationBindings::ToastGeneric()
        .and_then(|g| visuel.GetBinding(&g))
        .and_then(|b| b.GetTextElements())
        .map(|t| t.into_iter().filter_map(|t| t.Text().ok()).map(|t| propre(&t.to_string())).filter(|t| !t.is_empty()).collect())
        .unwrap_or_default();
    let info = u.AppInfo().ok();
    let app_id = info.as_ref().and_then(|a| a.AppUserModelId().ok()).map(|s| s.to_string()).unwrap_or_default();
    let affichage = info.as_ref().and_then(|a| a.DisplayInfo().ok());
    let appli = affichage.as_ref().and_then(|d| d.DisplayName().ok()).map(|s| s.to_string()).unwrap_or_default();
    let icone = icones
        .entry(app_id.clone())
        .or_insert_with(|| {
            stash::icone_appli(&app_id)
                .or_else(|| {
                    let logo = affichage?.GetLogo(windows::Foundation::Size { Width: 48.0, Height: 48.0 }).ok()?;
                    crate::media::decode_art(&logo.cast().ok()?)
                })
                .map(Arc::new)
        })
        .clone();
    let mut textes = textes.into_iter();
    let titre = textes.next().unwrap_or_else(|| appli.clone());
    Some(Notif { id, app_id, appli, titre, texte: textes.collect::<Vec<_>>().join(" "), quand: u.CreationTime().ok()?.UniversalTime, icone })
}

/// Une seule ligne, sans espaces en double.
pub(crate) fn propre(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Trois notifications inventées, pour les rendus.
    pub(crate) fn exemples() {
        let mut e = etat().lock().unwrap();
        let faire = |id, appli: &str, titre: &str, texte: &str, min: i64, rgb: u32| Notif {
            id,
            app_id: String::new(),
            appli: appli.into(),
            titre: titre.into(),
            texte: texte.into(),
            quand: maintenant() - min * 600_000_000,
            icone: Some(Arc::new(Image { w: 1, h: 1, px: vec![rgb] })),
        };
        e.liste = vec![
            faire(1, "Messages", "Camille", "On se rejoint à 18 h devant le cinéma ? J'ai déjà pris les billets pour tout le monde.", 2, 0xFF5B_65F2),
            faire(2, "Courriel", "Ta commande est en route", "Livraison prévue demain avant midi.", 41, 0xFF21_96F3),
            faire(3, "Calendrier", "Réunion dans 15 minutes", "", 75, 0xFF34_C759),
            faire(4, "Windows Update", "Redémarrage nécessaire", "Une mise à jour est prête.", 3000, 0xFFFF_9F0A),
            faire(5, "Téléchargements", "Fichier prêt", "archive.zip", 4000, 0xFFAF_52DE),
        ];
        e.vues = [2, 3, 4, 5].into();
    }

    /// Une vraie notification : arrivée, non vue, puis effacée (elle seule).
    #[test]
    #[ignore]
    fn aller_retour_reel() {
        let attendre = |f: &dyn Fn() -> bool| (0..60).any(|_| {
            std::thread::sleep(Duration::from_millis(200));
            f()
        });
        start(HWND::default(), 0);
        std::thread::sleep(Duration::from_secs(4));
        let avant: Vec<u32> = liste().iter().map(|n| n.id).collect();
        assert!(!compte().1);
        let script = r#"[void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime];$x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent(1);$x.GetElementsByTagName('text').Item(0).InnerText='Essai Ferrisdesk';$b=$x.GetElementsByTagName('binding').Item(0);$b.SetAttribute('template','ToastGeneric');[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($x))"#;
        assert!(std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", script]).status().unwrap().success());
        let essai = || liste().into_iter().find(|n| n.titre == "Essai Ferrisdesk" && !avant.contains(&n.id));
        assert!(attendre(&|| essai().is_some()), "jamais arrivée");
        assert!(compte().1, "doit être non vue");
        let n = essai().unwrap();
        println!("reçue de « {} » à {}, icône {}", n.appli, n.heure(), n.icone.is_some());
        retirer(n.id);
        std::thread::sleep(Duration::from_secs(5));
        let apres: Vec<u32> = liste().iter().map(|n| n.id).collect();
        assert_eq!(avant, apres, "elle seule doit avoir disparu");
    }

    /// La liste de ce PC, sans son contenu : `cargo test --release notifs_reelles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn notifs_reelles() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let l = Ecoute::Current().unwrap();
        let (mut icones, mut premiere) = (HashMap::new(), true);
        let t = std::time::Instant::now();
        relever(&l, false, &mut icones, &mut premiere);
        println!("première lecture : {:?}", t.elapsed());
        let t = std::time::Instant::now();
        relever(&l, false, &mut icones, &mut premiere);
        println!("relecture : {:?}", t.elapsed());
        for n in liste() {
            println!("{} {} titre {} texte {} icône {} ouvrable {}", n.id, n.heure(), n.titre.chars().count(), n.texte.chars().count(), n.icone.is_some(), stash::appli_existe(&n.app_id));
        }
        assert!(!compte().1);
    }
}
