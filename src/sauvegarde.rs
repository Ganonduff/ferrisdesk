//! Sauvegarde des réglages dans un seul fichier, et restauration.
//!
//! La sauvegarde contient les réglages, les enclos, les widgets (avec le texte des mémos) et
//! les places sous le rabat. Elle ne contient aucun fichier : seulement le nom de ceux que
//! chaque enclos avait, pour les reprendre s'ils sont sur le bureau.
//!
//! Restaurer remplace tout d'un coup. La sauvegarde est d'abord posée à côté
//! (`restauration.json`), Ferrisdesk redémarre, et elle prend la place des réglages avant
//! qu'ils soient lus. L'état d'avant est gardé (`avant-restauration.json`) pour y revenir.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::config::{self, Config};
use crate::enclos::EnclosData;
use crate::i18n::tr;
use crate::widgets::WidgetData;
use crate::{enclos, gardien, journal, stash, update, widgets};

const FORMAT: u32 = 1;
/// Une sauvegarde pèse quelques Ko : au-delà, c'est un autre fichier.
const TAILLE_MAX: u64 = 5 * 1024 * 1024;
const ATTENTE: &str = "restauration.json";
const AVANT: &str = "avant-restauration.json";
/// Le dossier de l'utilisateur, qui change de nom d'un PC à l'autre.
const PROFIL: &str = "%USERPROFILE%";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Sauvegarde {
    /// Version de Ferrisdesk qui l'a écrite.
    ferrisdesk: String,
    format: u32,
    date: String,
    reglages: Value,
    /// Ferrisdesk démarre avec Windows.
    #[serde(default)]
    demarrage: bool,
    #[serde(default)]
    enclos: Vec<EnclosData>,
    #[serde(default)]
    widgets: Vec<WidgetData>,
    /// Places sous le rabat (nom du fichier -> case).
    #[serde(default)]
    rabat: HashMap<String, usize>,
    /// Numéro de l'enclos -> noms de ses fichiers.
    #[serde(default)]
    contenu: BTreeMap<String, Vec<String>>,
}

fn maintenant() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

/// Nom proposé pour le fichier.
pub fn nom_propose() -> String {
    format!("Ferrisdesk {}.json", &maintenant()[..10])
}

/// Remplace le début des chemins, partout dans le document (`C:\Users\moi\…`).
fn chemins(v: &mut Value, de: &str, vers: &str) {
    match v {
        Value::String(s) => {
            let suite = match s.get(..de.len()) {
                Some(d) if d.eq_ignore_ascii_case(de) => &s[de.len()..],
                _ => return,
            };
            if suite.is_empty() || suite.starts_with(['\\', '/']) {
                *s = format!("{vers}{suite}");
            }
        }
        Value::Array(l) => l.iter_mut().for_each(|x| chemins(x, de, vers)),
        Value::Object(o) => o.values_mut().for_each(|x| chemins(x, de, vers)),
        _ => {}
    }
}

fn profil() -> Option<String> {
    std::env::var("USERPROFILE").ok().filter(|p| p.len() > 3)
}

fn ecrire(p: &Path, texte: &str) -> bool {
    // Écrit à côté puis renommé : jamais de fichier à moitié écrit.
    let tmp = p.with_extension("tmp");
    let ok = std::fs::write(&tmp, texte).is_ok() && std::fs::rename(&tmp, p).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

fn json<T: serde::de::DeserializeOwned + Default>(p: &Path) -> T {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

impl Sauvegarde {
    /// L'état actuel de Ferrisdesk.
    pub fn creer() -> Self {
        enclos::enregistrer();
        widgets::enregistrer();
        Self::depuis(&stash::app_dir(), &config::get(), stash::autostart_enabled())
    }

    fn depuis(app: &Path, c: &Config, demarrage: bool) -> Self {
        // Ce que Ferrisdesk a changé dans ce Windows-ci n'a pas de sens ailleurs.
        let c = Config { barre_etat_origine: 0, demarrer_origine: 0, corbeille_cachee: false, accueil_fait: true, dock_a_remplir: false, dock_repris: Vec::new(), ..c.clone() };
        let enclos: Vec<EnclosData> = json(&app.join("enclos.json"));
        let noms = |id: &str| -> Vec<String> {
            let l = stash::list_dir(&app.join("Enclos").join(id));
            l.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
        };
        let contenu = enclos.iter().flat_map(|e| e.contenus()).filter(|e| e.is_group()).map(|e| e.id.to_string()).map(|id| (id.clone(), noms(&id))).collect();
        Self {
            ferrisdesk: env!("CARGO_PKG_VERSION").into(),
            format: FORMAT,
            date: maintenant(),
            reglages: serde_json::to_value(c).unwrap_or_default(),
            demarrage,
            enclos,
            widgets: json(&app.join("widgets.json")),
            rabat: json(&app.join("rabat.json")),
            contenu,
        }
    }

    fn texte(&self) -> String {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(p) = profil() {
            chemins(&mut v, &p, PROFIL);
        }
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }

    pub fn enregistrer(&self, p: &Path) -> bool {
        ecrire(p, &self.texte())
    }

    fn analyser(texte: &str) -> Result<Self, String> {
        let autre = || tr("Ce fichier n'est pas une sauvegarde de Ferrisdesk.", "This file is not a Ferrisdesk backup.").to_string();
        let mut v: Value = serde_json::from_str(texte.trim_start_matches('\u{feff}')).map_err(|_| autre())?;
        let version = v.get("ferrisdesk").and_then(Value::as_str).and_then(update::version).ok_or_else(autre)?;
        let recente = v.get("format").and_then(Value::as_u64).is_some_and(|f| f > FORMAT as u64);
        if let Some(p) = profil() {
            chemins(&mut v, PROFIL, &p);
        }
        let lu = serde_json::from_value::<Self>(v).ok().and_then(|mut s| {
            s.reglages = serde_json::to_value(config::depuis(s.reglages)?).ok()?;
            Some(s)
        });
        match lu {
            Some(s) if !recente => Ok(s),
            _ if recente || Some(version) > update::version(env!("CARGO_PKG_VERSION")) => Err(tr(
                "Cette sauvegarde vient d'une version plus récente. Mets d'abord Ferrisdesk à jour (Réglages → À propos).",
                "This backup comes from a newer version. Update Ferrisdesk first (Settings → About).",
            )
            .into()),
            _ => Err(tr("Cette sauvegarde est abîmée : elle ne peut pas être restaurée.", "This backup is damaged and cannot be restored.").into()),
        }
    }

    pub fn lire(p: &Path) -> Result<Self, String> {
        if std::fs::metadata(p).is_ok_and(|m| m.len() > TAILLE_MAX) {
            return Self::analyser("");
        }
        let t = std::fs::read(p).map_err(|_| tr("Impossible de lire ce fichier.", "This file cannot be read.").to_string())?;
        Self::analyser(&String::from_utf8_lossy(&t))
    }

    /// « 22/12/2026 à 12:10 » (rien d'autre que des nombres : le fichier peut venir d'ailleurs).
    pub fn date(&self) -> String {
        let n: Vec<u32> = self.date.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect();
        let [a, m, j, h, min] = n[..] else { return "?".into() };
        if crate::i18n::langue() == config::Langue::Fr {
            format!("{j:02}/{m:02}/{a} à {h:02}:{min:02}")
        } else {
            format!("{a}-{m:02}-{j:02} {h:02}:{min:02}")
        }
    }

    /// « 9 enclos et 1 widget »
    pub fn resume(&self) -> String {
        let (e, w) = (self.enclos.len(), self.widgets.len());
        let pluriel = |n: usize| if n > 1 || (n == 0 && crate::i18n::langue() == config::Langue::En) { "s" } else { "" };
        format!("{e} {} {} {w} widget{}", if e == 1 { tr("enclos", "pen") } else { tr("enclos", "pens") }, tr("et", "and"), pluriel(w))
    }

    /// Prend la place des réglages, des enclos et des widgets de `app`. Aucun fichier n'est
    /// perdu : ceux qui n'ont plus d'enclos restent sur le bureau.
    /// Renvoie (fichiers à replacer dans un enclos, échecs).
    fn appliquer(&self, app: &Path, bureau: &Path) -> (usize, usize) {
        let anciens: Vec<EnclosData> = json(&app.join("enclos.json"));
        // (Un enclos à onglets compte pour plusieurs.)
        let contenus = |l: &[EnclosData]| l.iter().flat_map(|e| e.contenus()).collect::<Vec<_>>();
        let (anciens, voulus) = (contenus(&anciens), contenus(&self.enclos));
        let memes: Vec<String> = anciens.iter().filter(|e| e.is_group() && voulus.iter().any(|x| x.id == e.id && x.nom == e.nom && x.is_group())).map(|e| e.id.to_string()).collect();
        let r = gardien::redistribuer(app, bureau, &self.contenu, &memes, || {
            let ici = config::lire(&app.join("reglages.json")).unwrap_or_default();
            let mut c = config::depuis(self.reglages.clone()).unwrap_or_default();
            (c.barre_etat_origine, c.demarrer_origine, c.corbeille_cachee, c.accueil_fait) = (ici.barre_etat_origine, ici.demarrer_origine, ici.corbeille_cachee, true);
            let textes = [
                ("reglages.json", serde_json::to_string_pretty(&c)),
                ("enclos.json", serde_json::to_string_pretty(&self.enclos)),
                ("widgets.json", serde_json::to_string_pretty(&self.widgets)),
                ("rabat.json", serde_json::to_string_pretty(&self.rabat)),
            ];
            for (nom, t) in textes {
                if !t.is_ok_and(|t| ecrire(&app.join(nom), &t)) {
                    journal::log(&format!("Restauration : {nom} n'a pas pu être écrit"));
                }
            }
        });
        // Les dossiers vides des enclos disparus (`remove_dir` refuse un dossier plein).
        for e in anciens.iter().filter(|e| !voulus.iter().any(|x| x.id == e.id)) {
            let _ = std::fs::remove_dir(app.join("Enclos").join(e.id.to_string()));
        }
        r
    }
}

fn attente() -> PathBuf {
    stash::app_dir().join(ATTENTE)
}

/// L'état d'avant la dernière restauration, s'il y en a eu une.
pub fn avant() -> Option<Sauvegarde> {
    Sauvegarde::lire(&stash::app_dir().join(AVANT)).ok()
}

/// Garde l'état actuel, prépare la restauration, puis redémarre Ferrisdesk.
pub fn restaurer(s: &Sauvegarde, main: HWND) -> Result<(), String> {
    let echec = || tr("Impossible d'écrire dans le dossier de Ferrisdesk. Rien n'a changé.", "Cannot write to the Ferrisdesk folder. Nothing has changed.").to_string();
    if !Sauvegarde::creer().enregistrer(&stash::app_dir().join(AVANT)) || !s.enregistrer(&attente()) {
        return Err(echec());
    }
    if let Err(e) = update::redemarrer(main) {
        let _ = std::fs::remove_file(attente());
        return Err(format!("{}\n\n{e}", tr("Ferrisdesk n'a pas pu redémarrer. Rien n'a changé.", "Ferrisdesk could not restart. Nothing has changed.")));
    }
    Ok(())
}

/// Au démarrage, avant de lire les réglages. Vrai si une sauvegarde vient d'être restaurée.
pub fn au_demarrage() -> bool {
    if !attente().exists() {
        return false;
    }
    let lu = Sauvegarde::lire(&attente());
    // Retirée avant tout : quoi qu'il arrive ensuite, on ne recommence pas à chaque démarrage.
    let _ = std::fs::remove_file(attente());
    let Ok(s) = lu else {
        journal::log("Restauration : sauvegarde illisible, rien n'a changé");
        return false;
    };
    let (n, rates) = s.appliquer(&stash::app_dir(), &stash::desktop_dir());
    journal::log(&format!("Sauvegarde du {} restaurée ({}) : {n} élément(s) d'enclos à replacer, {rates} échec(s)", s.date, s.resume()));
    if s.demarrage != stash::autostart_enabled() {
        stash::set_autostart(s.demarrage);
    }
    config::recharger();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Un faux PC : son dossier de données et son bureau.
    struct Pc(PathBuf);
    impl Pc {
        fn neuf(nom: &str) -> Self {
            let d = std::env::temp_dir().join(format!("ferrisdesk-sauvegarde-{nom}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("app/Enclos")).unwrap();
            fs::create_dir_all(d.join("bureau")).unwrap();
            Self(d)
        }
        fn app(&self) -> PathBuf {
            self.0.join("app")
        }
        fn bureau(&self) -> PathBuf {
            self.0.join("bureau")
        }
        fn enclos(&self, l: &[(u64, &str, &[&str])]) {
            let v: Vec<EnclosData> = l.iter().map(|(id, nom, _)| EnclosData { id: *id, nom: nom.to_string(), ..Default::default() }).collect();
            fs::write(self.app().join("enclos.json"), serde_json::to_string(&v).unwrap()).unwrap();
            for (id, nom, fichiers) in l {
                let d = self.app().join("Enclos").join(id.to_string());
                fs::create_dir_all(&d).unwrap();
                fichiers.iter().for_each(|f| fs::write(d.join(f), format!("{nom}/{f}")).unwrap());
            }
        }
        fn poser(&self, f: &str) {
            fs::write(self.bureau().join(f), f).unwrap();
        }
        fn restaurer(&self, s: &Sauvegarde) {
            s.appliquer(&self.app(), &self.bureau());
            // La suite du démarrage : chaque enclos reprend ses fichiers.
            let l: Vec<EnclosData> = json(&self.app().join("enclos.json"));
            let ids: Vec<String> = l.iter().filter(|e| e.is_group()).map(|e| e.id.to_string()).collect();
            gardien::rentrer(&self.app().join("Enclos"), &self.app().join("sorties.json"), &ids);
        }
        fn dans(&self, d: &str) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(self.0.join(d)).map(|l| l.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
            v.sort();
            v
        }
        fn sauver(&self, c: &Config) -> Sauvegarde {
            let f = self.0.join("sauvegarde.json");
            assert!(Sauvegarde::depuis(&self.app(), c, true).enregistrer(&f));
            Sauvegarde::lire(&f).unwrap()
        }
    }
    impl Drop for Pc {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn retour_sur_le_meme_pc() {
        let pc = Pc::neuf("meme");
        pc.enclos(&[(1, "Jeux", &["a.lnk", "commun.txt"]), (2, "Web", &["b.lnk", "commun.txt"]), (3, "Reste", &["r.txt"])]);
        fs::write(pc.app().join("rabat.json"), r#"{"x.lnk": 7}"#).unwrap();
        fs::write(pc.app().join("widgets.json"), r#"[{"id": 1, "kind": "memo", "todos": [{"texte": "lait", "fait": true}]}]"#).unwrap();
        let s = pc.sauver(&Config { dock_taille: 64, barre_etat_origine: 9, demarrer_origine: 9, ..Default::default() });
        // Depuis : a.lnk a changé d'enclos, b.lnk est retourné sur le bureau, « Reste » a disparu
        // (r.txt aussi), un fichier est arrivé dans « Web » et un nouvel enclos existe.
        let _ = fs::remove_dir_all(pc.app().join("Enclos"));
        pc.enclos(&[(1, "Autre nom", &["commun.txt", "recent1.txt"]), (2, "Web", &["a.lnk", "commun.txt", "recent2.txt"]), (4, "Nouveau", &["n.txt"])]);
        pc.poser("b.lnk");
        pc.poser("libre.txt");
        fs::write(pc.app().join("widgets.json"), "[]").unwrap();
        fs::write(pc.app().join("reglages.json"), r#"{"dock_taille": 30, "barre_etat_origine": 257, "demarrer_origine": 2, "corbeille_cachee": true}"#).unwrap();
        pc.restaurer(&s);
        assert_eq!(pc.dans("app/Enclos/1"), ["a.lnk", "commun.txt"]);
        assert_eq!(pc.dans("app/Enclos/2"), ["b.lnk", "commun.txt", "recent2.txt"]);
        // Chaque « commun.txt » est resté dans son enclos.
        assert_eq!(fs::read_to_string(pc.app().join("Enclos/2/commun.txt")).unwrap(), "Web/commun.txt");
        // Sans enclos où aller : sur le bureau, rien n'est perdu.
        assert_eq!(pc.dans("bureau"), ["libre.txt", "n.txt", "recent1.txt"]);
        assert!(!pc.app().join("Enclos/4").exists() && !pc.app().join("sorties.json").exists());
        let c = config::lire(&pc.app().join("reglages.json")).unwrap();
        // L'état de ce Windows-ci n'est pas remplacé par celui de la sauvegarde.
        assert_eq!((c.dock_taille, c.barre_etat_origine, c.demarrer_origine, c.corbeille_cachee, c.accueil_fait), (64, 257, 2, true, true));
        let w: Vec<WidgetData> = json(&pc.app().join("widgets.json"));
        assert_eq!((w.len(), w[0].todos[0].texte.as_str()), (1, "lait"));
        assert_eq!(json::<HashMap<String, usize>>(&pc.app().join("rabat.json")).get("x.lnk"), Some(&7));
    }

    #[test]
    fn autre_pc() {
        let a = Pc::neuf("ancien");
        a.enclos(&[(1, "Jeux", &["a.lnk", "perdu.lnk"]), (2, "Web", &["B.lnk"])]);
        let home = profil().unwrap();
        let app = format!("{}\\Applis\\x.exe", home.to_uppercase());
        let voisin = format!("{home}2\\y.exe");
        let s = Sauvegarde::depuis(&a.app(), &Config { dock_apps: vec![app, voisin.clone()], agenda_source: "https://exemple.org/a.ics".into(), ..Default::default() }, false);
        // Le nom de l'utilisateur n'est pas dans le fichier, et revient à la lecture.
        let t = s.texte();
        assert!(t.contains(r"%USERPROFILE%\\Applis\\x.exe"));
        let s = Sauvegarde::analyser(&t).unwrap();
        let c = config::depuis(s.reglages.clone()).unwrap();
        assert_eq!(c.dock_apps, [format!("{home}\\Applis\\x.exe"), voisin]);
        assert_eq!(c.agenda_source, "https://exemple.org/a.ics");
        // PC neuf : seuls les fichiers du même nom, sur le bureau, rentrent dans leur enclos.
        let b = Pc::neuf("nouveau");
        ["a.lnk", "b.lnk", "autre.txt"].iter().for_each(|f| b.poser(f));
        b.restaurer(&s);
        assert_eq!((b.dans("app/Enclos/1"), b.dans("app/Enclos/2"), b.dans("bureau")), (vec!["a.lnk".to_string()], vec!["b.lnk".into()], vec!["autre.txt".into()]));
    }

    /// Aller-retour sur une copie de vraies données (`LOCALAPPDATA` : un dossier d'essai où
    /// elles ont été copiées) : rien ne doit avoir changé.
    #[test]
    #[ignore]
    fn aller_retour_copie() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let pc = Pc::neuf("copie");
        let (app, copie) = (stash::app_dir(), pc.app());
        let noms = ["reglages.json", "enclos.json", "widgets.json", "rabat.json"];
        noms.iter().for_each(|n| fs::copy(app.join(n), copie.join(n)).map(|_| ()).unwrap());
        for d in fs::read_dir(app.join("Enclos")).unwrap().flatten() {
            fs::create_dir_all(copie.join("Enclos").join(d.file_name())).unwrap();
            for f in stash::list_dir(&d.path()) {
                let vers = copie.join("Enclos").join(d.file_name()).join(f.file_name().unwrap());
                if f.is_dir() { fs::create_dir(vers) } else { fs::copy(f, vers).map(|_| ()) }.unwrap();
            }
        }
        let etat = || {
            let c = |n: &str| json::<Value>(&copie.join(n));
            let r = serde_json::to_value(config::lire(&copie.join("reglages.json")).unwrap()).unwrap();
            (r, c("enclos.json"), c("widgets.json"), c("rabat.json"), pc.dans("app/Enclos").iter().map(|d| (d.clone(), pc.dans(&format!("app/Enclos/{d}")))).collect::<Vec<_>>())
        };
        let avant = etat();
        let s = pc.sauver(&config::lire(&copie.join("reglages.json")).unwrap());
        // Tout est remis à neuf, puis restauré.
        fs::write(copie.join("reglages.json"), serde_json::json!({"barre_etat_origine": avant.0["barre_etat_origine"], "corbeille_cachee": avant.0["corbeille_cachee"]}).to_string()).unwrap();
        fs::write(copie.join("widgets.json"), "[]").unwrap();
        fs::write(copie.join("rabat.json"), "{}").unwrap();
        pc.restaurer(&s);
        println!("{} ; {} fichier(s) dans les enclos ; {} octets", s.resume(), avant.4.iter().map(|d| d.1.len()).sum::<usize>(), s.texte().len());
        assert!(etat() == avant && pc.dans("bureau").is_empty());
        assert!(!s.texte().contains(&profil().unwrap().replace('\\', "\\\\")));
    }

    #[test]
    fn mauvais_fichiers() {
        let pc = Pc::neuf("mauvais");
        pc.enclos(&[(1, "Jeux", &["a.lnk"])]);
        let bon = pc.sauver(&Config::default()).texte();
        assert!(Sauvegarde::analyser(&format!("\u{feff}{bon}")).is_ok());
        let v: Value = serde_json::from_str(&bon).unwrap();
        let avec = |k: &str, x: Value| {
            let mut v = v.clone();
            v[k] = x;
            Sauvegarde::analyser(&v.to_string()).err()
        };
        let autre = Sauvegarde::analyser("").err();
        assert!(autre.is_some());
        for t in ["bonjour", "[]", "{}", r#"{"dock": true}"#, &bon[..bon.len() / 2]] {
            assert_eq!(Sauvegarde::analyser(t).err(), autre, "{t}");
        }
        // Abîmée, ou écrite par une version plus récente : deux explications différentes.
        let abimee = avec("reglages", serde_json::json!({"theme": "bizarre"}));
        let recente = avec("format", 2.into());
        assert!(abimee.is_some() && recente.is_some() && abimee != recente && abimee != autre && recente != autre);
        let mut w = v.clone();
        (w["ferrisdesk"], w["reglages"]["theme"]) = ("99.0.0".into(), "nouveau".into());
        assert_eq!(Sauvegarde::analyser(&w.to_string()).err(), recente);
        assert_eq!(avec("ferrisdesk", "99.0.0".into()), None); // plus récente, mais lisible
        assert_eq!(avec("date", "<n'importe quoi>".into()), None);
        // Un nom de fichier piégé ne sort pas du bureau.
        fs::write(pc.0.join("secret.txt"), "s").unwrap();
        let mut s = Sauvegarde::analyser(&bon).unwrap();
        s.contenu.insert("1".into(), vec!["..\\secret.txt".into(), "a.lnk".into()]);
        s.contenu.insert("..\\..".into(), vec!["a.lnk".into()]);
        pc.restaurer(&s);
        assert!(pc.0.join("secret.txt").exists());
        assert_eq!((pc.dans("app/Enclos/1").len() + pc.dans("bureau").len(), pc.dans("app/Enclos")), (1, vec!["1".to_string()]));
    }
}
