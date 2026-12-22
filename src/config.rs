//! Réglages de Ferrisdesk, enregistrés dans %LOCALAPPDATA%\Ferrisdesk\reglages.json.
//!
//! Tout le programme lit les réglages avec `get()` et les change avec
//! `update()`, qui les enregistre aussitôt.

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::stash;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Langue {
    Auto,
    Fr,
    En,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Coin {
    HautDroite,
    HautGauche,
    BasDroite,
    BasGauche,
}

impl Coin {
    pub fn left(self) -> bool {
        matches!(self, Coin::HautGauche | Coin::BasGauche)
    }
    pub fn bottom(self) -> bool {
        matches!(self, Coin::BasDroite | Coin::BasGauche)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum CouleurReserve {
    Sombre,
    Graphite,
    BleuNuit,
    Accent,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DosRabat {
    /// Le fond d'écran (animé ou non), capturé en direct.
    FondEcran,
    /// Une feuille de papier crème, plus léger pour le processeur.
    Papier,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Systeme,
    Sombre,
    Clair,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum TailleIcones {
    Petite,
    Moyenne,
    Grande,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Effet {
    /// Flou + grain, comme du verre dépoli (Acrylic).
    VerreDepoli,
    /// Mica : le fond d'écran, très flouté et teinté.
    Flou,
    /// Fond plein, sans transparence.
    Teinte,
    /// Vitre claire : on voit le fond d'écran net à travers, avec un léger reflet.
    VerreTransparent,
}

impl Effet {
    /// Opacité de la couleur de l'enclos, selon le réglage (en %).
    pub fn voile(self, opacite: u32) -> f32 {
        let a = opacite as f32 / 100.0;
        match self {
            Effet::Teinte => 0.6 + a * 0.4, // la teinte couvre tout
            Effet::VerreTransparent => a * 0.4,
            _ => a,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum IlotStyle {
    /// Pilule flottante sous le bord de l'écran.
    Pilule,
    /// Encoche collée au bord, comme sur un MacBook.
    Encoche,
    /// Barre sur toute la largeur.
    Barre,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum IlotCouleur {
    Noir,
    Graphite,
    Clair,
    Accent,
    Translucide,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum IlotPosition {
    Gauche,
    Centre,
    Droite,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub langue: Langue,
    pub au_dessus: bool,
    /// Le coin replié du bureau est affiché.
    pub rabat: bool,
    /// La fenêtre d'accueil a été vue. (Absent d'un fichier d'avant son arrivée : utilisateur
    /// existant, on ne la lui montre pas.)
    #[serde(default = "vrai")]
    pub accueil_fait: bool,
    pub coin: Coin,
    /// Taille du rabat ouvert, en pixels à 100 % (mesurée le long d'un bord).
    pub taille_ouvert: u32,
    /// Taille du petit coin replié, en pixels à 100 %.
    pub taille_ferme: u32,
    pub couleur_reserve: CouleurReserve,
    pub dos_rabat: DosRabat,
    pub theme: Theme,

    // --- Enclos ---
    /// Double-clic sur le bureau vide : cacher / montrer les enclos.
    #[serde(alias = "fences_double_clic")]
    pub enclos_double_clic: bool,
    /// Le double-clic cache aussi les icônes du bureau.
    #[serde(alias = "fences_cacher_icones")]
    pub enclos_cacher_icones: bool,
    /// Les nouveaux fichiers posés sur le bureau sont rangés selon les règles.
    #[serde(alias = "fences_tri_auto")]
    pub enclos_tri_auto: bool,
    /// Un enclos replié se déplie quand la souris passe dessus.
    #[serde(alias = "fences_survol")]
    pub enclos_survol: bool,
    #[serde(alias = "fences_icones")]
    pub enclos_icones: TailleIcones,
    #[serde(alias = "fences_effet")]
    pub enclos_effet: Effet,
    /// Opacité de la teinte des enclos, en %.
    #[serde(alias = "fences_opacite")]
    pub enclos_opacite: u32,
    /// Tous les enclos verrouillés : ni déplacement ni redimensionnement.
    #[serde(alias = "fences_verrou")]
    pub enclos_verrou: bool,
    /// Dessiner un rectangle sur le bureau propose de créer un enclos.
    #[serde(alias = "fences_dessiner")]
    pub enclos_dessiner: bool,
    /// La barre de titre des enclos est masquée (par-dessus les icônes quand elle apparaît).
    #[serde(alias = "enclos_titre_auto", alias = "fences_titre_auto")]
    pub enclos_titre_masque: bool,
    /// Quand elle est masquée : elle réapparaît au passage de la souris (sinon, jamais).
    pub enclos_titre_survol: bool,

    // --- Îlot ---
    pub ilot: bool,
    pub ilot_style: IlotStyle,
    pub ilot_couleur: IlotCouleur,
    pub ilot_position: IlotPosition,
    /// Taille de l'îlot, en %.
    pub ilot_taille: u32,
    /// Opacité du fond de l'îlot, en %.
    pub ilot_opacite: u32,
    pub ilot_date: bool,
    pub ilot_secondes: bool,
    /// Le morceau en cours est épinglé dans l'îlot replié (l'onglet Lecture reste toujours là).
    pub ilot_media: bool,
    /// Cloche à gauche de l'heure, et onglet Notifications.
    pub ilot_notifs: bool,
    /// Chaque nouvelle notification s'annonce quelques secondes dans l'îlot replié.
    pub ilot_notif_annonce: bool,
    pub ilot_batterie: bool,
    /// La molette sur l'îlot change le volume.
    pub ilot_molette: bool,
    /// L'îlot se réduit en fine ligne et revient quand la souris s'approche.
    pub ilot_ligne: bool,
    /// L'îlot se cache pendant les jeux et vidéos en plein écran.
    pub ilot_plein_ecran: bool,
    /// Étagère : fichiers déposés sur l'îlot, gardés sous la main.
    /// L'îlot se range en haut de l'écran et revient quand la souris touche le bord.
    pub ilot_auto: bool,
    /// Avec `ilot_auto` : seulement si une fenêtre est maximisée sur son écran.
    pub ilot_auto_max: bool,
    /// L'îlot montre le volume à la place de la barre de Windows.
    pub remplace_volume: bool,
    /// L'îlot annonce les notifications à la place des bulles de Windows.
    pub remplace_bulles: bool,
    pub ilot_etagere: bool,
    /// Historique des textes copiés (en mémoire seulement).
    pub ilot_presse: bool,
    /// Petite bulle « Copié » dans l'îlot à chaque copie.
    pub ilot_bulle_copie: bool,
    /// Son à la fin du minuteur et des phases du Pomodoro.
    pub ilot_son: bool,
    /// Pomodoro : minutes de concentration et de pause.
    pub pomodoro_travail: u32,
    pub pomodoro_pause: u32,
    /// Applis (nom du .exe, en minuscules) pendant lesquelles l'îlot se cache.
    pub ilot_discret: Vec<String>,
    /// Applis épinglées dans l'onglet Applis de l'îlot (« sys:calc »... ou un chemin).
    pub ilot_apps: Vec<String>,
    /// Applis épinglées dans la pilule, à gauche / à droite de l'heure (visibles au repos).
    pub ilot_pilule_gauche: Vec<String>,
    pub ilot_pilule_droite: Vec<String>,
    /// Processeur et mémoire affichés dans la pilule.
    pub ilot_perf: bool,
    /// Météo dans l'îlot (va en ligne : Open-Meteo).
    pub ilot_meteo: bool,
    /// Nombre de mises à jour dans l'îlot replié (cherchées alors toutes les 3 heures).
    pub ilot_maj: bool,
    /// Applis (identifiants winget) dont on ne propose plus la mise à jour.
    pub maj_masquees: Vec<String>,
    pub meteo_ville: String,
    pub meteo_lat: f64,
    pub meteo_lon: f64,

    // --- Dock ---
    pub dock: bool,
    /// Taille des icônes du dock, en pixels à 100 %.
    pub dock_taille: u32,
    /// Couleur du fond (les mêmes que l'îlot) et son opacité, en %.
    pub dock_couleur: IlotCouleur,
    pub dock_opacite: u32,
    /// Les icônes grossissent sous la souris.
    pub dock_loupe: bool,
    /// Montrer aussi chaque fenêtre réduite à droite du dock (comme macOS).
    pub dock_reduites: bool,
    /// Le dock se cache et revient quand la souris touche le bas de l'écran.
    pub dock_auto: bool,
    /// Avec `dock_auto` : ne se masque que si une fenêtre est maximisée sur son écran.
    pub dock_auto_max: bool,
    /// Performances du PC entre la Corbeille et la zone de notification.
    pub dock_perf: bool,
    /// Mesures affichées (dock, îlot et widget).
    pub perf_mesures: Vec<crate::perf::Mesure>,
    /// Applis gardées dans le dock (chemins).
    pub dock_apps: Vec<String>,
    /// Le dock remplace la barre des tâches de Windows (cachée tant que Ferrisdesk tourne).
    pub dock_barre: bool,
    /// État d'origine de la barre des tâches (pour la remettre exactement), 0 = inconnu.
    pub barre_etat_origine: u32,
    /// La Corbeille a été cachée du bureau depuis le dock (remontrée quand Ferrisdesk se ferme).
    pub corbeille_cachee: bool,
    /// Un dock sur chaque écran (sinon seulement sur le principal).
    pub dock_tous_ecrans: bool,
    /// Chaque écran garde ses propres applis épinglées (`dock_apps_ecran`).
    pub dock_par_ecran: bool,
    pub dock_apps_ecran: std::collections::BTreeMap<String, Vec<String>>,
    /// Chaque dock ne montre que les fenêtres ouvertes sur son écran.
    pub dock_fenetres_ecran: bool,
    /// Aperçu des fenêtres au survol d'une icône.
    pub dock_apercus: bool,
    /// Pastilles (Corbeille, messages non lus...).
    pub dock_pastilles: bool,
    /// Heure dans le dock ; sinon elle reste à l'îlot.
    pub dock_heure: bool,
    /// Zone de notification dans le dock ; sinon dans un onglet de l'îlot.
    pub dock_zone: bool,
    /// Un îlot sur chaque écran.
    pub ilot_tous_ecrans: bool,

    /// « Réglages de Ferrisdesk » dans le menu clic droit du bureau.
    pub menu_bureau: bool,
    /// La touche Impr écran ouvre la capture de Windows.
    pub impr_ecran: bool,

    // --- Mises à jour ---
    /// Cherche une nouvelle version sur GitHub au démarrage, puis toutes les 6 heures.
    pub maj_auto: bool,

    // --- Widgets ---
    /// Calendrier .ics : un lien (https://, webcal://) ou un fichier.
    pub agenda_source: String,
    /// L'horloge affiche les secondes.
    pub widget_secondes: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            langue: Langue::Auto,
            au_dessus: false,
            rabat: true,
            accueil_fait: false,
            coin: Coin::HautDroite,
            taille_ouvert: 616,
            taille_ferme: 30,
            couleur_reserve: CouleurReserve::Sombre,
            dos_rabat: DosRabat::FondEcran,
            theme: Theme::Systeme,
            enclos_double_clic: true,
            enclos_cacher_icones: true,
            enclos_tri_auto: false,
            enclos_survol: true,
            enclos_icones: TailleIcones::Moyenne,
            enclos_effet: Effet::VerreDepoli,
            enclos_opacite: 35,
            enclos_verrou: false,
            enclos_dessiner: true,
            enclos_titre_masque: false,
            enclos_titre_survol: true,
            ilot: true,
            ilot_style: IlotStyle::Pilule,
            ilot_couleur: IlotCouleur::Noir,
            ilot_position: IlotPosition::Centre,
            ilot_taille: 100,
            ilot_opacite: 100,
            ilot_date: false,
            ilot_secondes: false,
            ilot_media: true,
            ilot_notifs: true,
            ilot_notif_annonce: true,
            ilot_batterie: true,
            ilot_molette: true,
            ilot_ligne: false,
            ilot_plein_ecran: true,
            ilot_auto: false,
            ilot_auto_max: true,
            remplace_volume: false,
            remplace_bulles: false,
            ilot_etagere: true,
            ilot_presse: true,
            ilot_bulle_copie: true,
            ilot_son: true,
            pomodoro_travail: 25,
            pomodoro_pause: 5,
            ilot_discret: Vec::new(),
            ilot_apps: APPLIS_SYSTEME.iter().map(|s| s.to_string()).collect(),
            ilot_pilule_gauche: Vec::new(),
            ilot_pilule_droite: Vec::new(),
            ilot_perf: false,
            ilot_meteo: false,
            ilot_maj: false,
            maj_masquees: Vec::new(),
            meteo_ville: String::new(),
            meteo_lat: 0.0,
            meteo_lon: 0.0,
            dock: true,
            dock_taille: 48,
            dock_couleur: IlotCouleur::Noir,
            dock_opacite: 62,
            dock_loupe: true,
            dock_reduites: true,
            dock_auto: false,
            dock_auto_max: false,
            dock_perf: false,
            perf_mesures: crate::perf::MESURES.to_vec(),
            dock_apps: Vec::new(),
            dock_barre: false,
            barre_etat_origine: 0,
            corbeille_cachee: false,
            dock_tous_ecrans: true,
            dock_par_ecran: false,
            dock_apps_ecran: Default::default(),
            dock_fenetres_ecran: true,
            dock_apercus: true,
            dock_pastilles: true,
            dock_heure: true,
            dock_zone: true,
            ilot_tous_ecrans: true,
            menu_bureau: true,
            impr_ecran: true,
            maj_auto: true,
            agenda_source: String::new(),
            widget_secondes: true,
        }
    }
}

pub const OUVERT_MIN: u32 = 360;
pub const OUVERT_MAX: u32 = 900;
pub const FERME_MIN: u32 = 16;
pub const FERME_MAX: u32 = 80;

fn path() -> std::path::PathBuf {
    stash::app_dir().join("reglages.json")
}

fn vrai() -> bool {
    true
}

/// Réglages d'un nouvel utilisateur. Ce qui surprend ou garde des données privées ne
/// s'active que s'il le demande (fenêtre d'accueil).
fn neuf() -> Config {
    Config { enclos_double_clic: false, ilot_presse: false, ..Config::default() }
}

fn load() -> Config {
    let mut c = neuf();
    if let Ok(txt) = std::fs::read_to_string(path()) {
        c.accueil_fait = true; // fichier illisible : pas un nouvel utilisateur pour autant
        if let Ok(c) = serde_json::from_str::<Config>(&txt) {
            return c.clamped();
        }
    }
    // Première fois : on reprend l'ancien reglages.txt s'il existe.
    if let Some(v) = stash::load_setting("au_dessus") {
        c.accueil_fait = true;
        c.au_dessus = v == "1";
    }
    if let Some(v) = stash::load_setting("coin") {
        c.coin = match v.as_str() {
            "hg" => Coin::HautGauche,
            "bd" => Coin::BasDroite,
            "bg" => Coin::BasGauche,
            _ => Coin::HautDroite,
        };
    }
    save(&c);
    c
}

/// Raccourcis système de l'onglet Applis de l'îlot.
pub const APPLIS_SYSTEME: [&str; 7] = ["sys:calc", "sys:taskmgr", "sys:desktop", "sys:explorer", "sys:terminal", "sys:capture", "sys:settings"];

impl Config {
    fn clamped(mut self) -> Self {
        self.taille_ouvert = self.taille_ouvert.clamp(OUVERT_MIN, OUVERT_MAX);
        self.taille_ferme = self.taille_ferme.clamp(FERME_MIN, FERME_MAX);
        self.enclos_opacite = self.enclos_opacite.min(90);
        self.ilot_taille = self.ilot_taille.clamp(70, 160);
        self.ilot_opacite = self.ilot_opacite.clamp(30, 100);
        self.pomodoro_travail = self.pomodoro_travail.clamp(5, 90);
        self.pomodoro_pause = self.pomodoro_pause.clamp(1, 30);
        self.dock_taille = self.dock_taille.clamp(28, 96);
        self.dock_opacite = self.dock_opacite.clamp(30, 100);
        // Les raccourcis système sont toujours proposés dans l'onglet Applis.
        for id in APPLIS_SYSTEME {
            if !self.ilot_apps.iter().any(|a| a == id) {
                self.ilot_apps.push(id.into());
            }
        }
        self
    }
}

fn save(c: &Config) {
    let _ = std::fs::create_dir_all(stash::app_dir());
    if let Ok(txt) = serde_json::to_string_pretty(c) {
        let _ = std::fs::write(path(), txt);
    }
}

fn cell() -> &'static Mutex<Config> {
    static C: OnceLock<Mutex<Config>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(load()))
}

/// Copie des réglages actuels.
pub fn get() -> Config {
    cell().lock().map(|c| c.clone()).unwrap_or_default()
}

/// Change les réglages et les enregistre.
pub fn update(f: impl FnOnce(&mut Config)) {
    if let Ok(mut c) = cell().lock() {
        f(&mut c);
        *c = c.clone().clamped();
        save(&c);
    }
}

/// Remet tous les réglages par défaut.
pub fn reset() {
    update(|c| *c = Config { accueil_fait: true, ..neuf() });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nouvel utilisateur, utilisateur d'avant l'accueil, fichier illisible. Lancé avec un
    /// LOCALAPPDATA d'essai : `cargo test premier_lancement -- --ignored`
    #[test]
    #[ignore]
    fn premier_lancement() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = std::fs::remove_file(path());
        let c = load();
        assert!(!c.accueil_fait && c.rabat && c.ilot && c.dock);
        assert!(!c.enclos_double_clic && !c.ilot_presse && !c.dock_barre);
        // Pas encore validé : l'accueil revient au lancement suivant.
        assert!(!load().accueil_fait);
        // Un fichier d'une version précédente : pas d'accueil, et ses choix sont gardés.
        std::fs::write(path(), r#"{"ilot_presse": true, "enclos_double_clic": true, "dock_barre": true}"#).unwrap();
        let c = load();
        assert!(c.accueil_fait && c.rabat && c.ilot_presse && c.enclos_double_clic && c.dock_barre);
        std::fs::write(path(), "pas du json").unwrap();
        assert!(load().accueil_fait);
        let _ = std::fs::remove_file(path());
    }
}
