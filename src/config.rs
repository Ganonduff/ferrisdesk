//! Réglages de Ferrisdesk, enregistrés dans %LOCALAPPDATA%\Ferrisdesk\reglages.json.
//!
//! Tout le programme lit les réglages avec `get()` et les change avec
//! `update()`, qui les enregistre aussitôt.

use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::{reglages, stash};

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

/// Où la recherche continue sur le web.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum MoteurWeb {
    Aucun,
    Google,
    Bing,
    DuckDuckGo,
    Qwant,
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

/// Ce qui reste du fond, selon la transparence réglée (en %). Le contenu, lui, reste net.
pub fn reste(transparence: u32) -> f32 {
    1.0 - transparence.min(100) as f32 / 100.0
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

/// Couleur du fond : les mêmes choix pour les enclos, les widgets, l'îlot et le dock.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Couleur {
    /// (« sombre » dans les fichiers : le nom d'origine, chez les enclos.)
    #[serde(rename = "sombre", alias = "noir")]
    Noir,
    Graphite,
    Clair,
    Bleu,
    Vert,
    Violet,
    Rouge,
    Accent,
}

pub const COULEURS: [Couleur; 8] = [Couleur::Noir, Couleur::Graphite, Couleur::Clair, Couleur::Bleu, Couleur::Vert, Couleur::Violet, Couleur::Rouge, Couleur::Accent];

impl Couleur {
    pub fn nom(self) -> &'static str {
        match self {
            Couleur::Noir => tr("Noir", "Black"),
            Couleur::Graphite => tr("Graphite", "Graphite"),
            Couleur::Clair => tr("Clair", "Light"),
            Couleur::Bleu => tr("Bleu", "Blue"),
            Couleur::Vert => tr("Vert", "Green"),
            Couleur::Violet => tr("Violet", "Purple"),
            Couleur::Rouge => tr("Rouge", "Red"),
            Couleur::Accent => tr("Accent de Windows", "Windows accent"),
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Couleur::Noir => [14, 14, 18],
            Couleur::Graphite => [42, 42, 46],
            Couleur::Clair => [246, 246, 250],
            Couleur::Bleu => [18, 56, 120],
            Couleur::Vert => [18, 86, 58],
            Couleur::Violet => [70, 38, 112],
            Couleur::Rouge => [112, 28, 40],
            Couleur::Accent => reglages::accent().map(|v| (v as f32 * 0.6) as u8),
        }
    }

    /// Couleur du texte posé dessus.
    pub fn texte(self) -> [u8; 3] {
        if self == Couleur::Clair {
            [24, 24, 30]
        } else {
            [250, 250, 252]
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum IlotPosition {
    Gauche,
    Centre,
    Droite,
}

/// Le côté de l'écran où sont les aperçus des bureaux virtuels.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum BureauxCote {
    Gauche,
    Droite,
}

/// Le bord de l'écran où est le dock.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DockCote {
    Bas,
    Haut,
    Gauche,
    Droite,
}

impl DockCote {
    pub const TOUS: [DockCote; 4] = [DockCote::Bas, DockCote::Haut, DockCote::Gauche, DockCote::Droite];

    /// Les icônes sont l'une sous l'autre.
    pub fn vertical(self) -> bool {
        matches!(self, DockCote::Gauche | DockCote::Droite)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub langue: Langue,
    pub au_dessus: bool,
    /// Au-dessus des fenêtres, le rabat se cache quand même pendant les jeux et vidéos en plein écran.
    pub rabat_plein_ecran: bool,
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
    /// Couleur des nouveaux enclos (chacun peut ensuite avoir la sienne).
    pub enclos_couleur: Couleur,
    /// Opacité de la teinte des enclos, en %.
    #[serde(alias = "fences_opacite")]
    pub enclos_opacite: u32,
    /// À quel point tout le fond s'efface, en %.
    pub enclos_transparence: u32,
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
    pub ilot_couleur: Couleur,
    pub ilot_position: IlotPosition,
    /// Taille de l'îlot, en %.
    pub ilot_taille: u32,
    /// Opacité du fond de l'îlot, en %.
    pub ilot_opacite: u32,
    /// Ce qu'on voit derrière le fond (voir `Effet`).
    pub ilot_effet: Effet,
    /// À quel point tout le fond s'efface, en %.
    pub ilot_transparence: u32,
    pub ilot_date: bool,
    pub ilot_secondes: bool,
    /// Le morceau en cours est épinglé dans l'îlot replié (l'onglet Lecture reste toujours là).
    pub ilot_media: bool,
    /// Cloche à gauche de l'heure, et onglet Notifications.
    pub ilot_notifs: bool,
    /// Chaque nouvelle notification s'annonce quelques secondes dans l'îlot replié.
    pub ilot_notif_annonce: bool,
    pub ilot_batterie: bool,
    /// Un signe quand une appli se sert du micro ou de la caméra (voir temoin.rs).
    pub ilot_temoin: bool,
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
    /// L'îlot s'ouvre sur l'accueil (un résumé), et non sur le dernier onglet vu.
    pub ilot_accueil: bool,
    /// Historique de ce qui est copié (voir copies.rs).
    pub ilot_presse: bool,
    /// Le retrouver après un redémarrage : il est alors écrit sur le disque, chiffré.
    pub presse_garder: bool,
    /// Un clic colle dans la fenêtre d'avant (sinon, il copie seulement).
    pub presse_coller: bool,
    /// Une image copiée se montre un instant sous l'îlot, prête à être glissée ailleurs.
    pub presse_images: bool,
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
    /// Clic droit sur une appli du menu Démarrer de Windows : l'îlot propose de l'épingler.
    pub ilot_demarrer: bool,
    /// Processeur et mémoire affichés dans la pilule.
    pub ilot_perf: bool,
    /// Météo dans l'îlot (va en ligne : Open-Meteo).
    pub ilot_meteo: bool,
    /// Nombre de mises à jour dans l'îlot replié (cherchées alors toutes les 3 heures).
    pub ilot_maj: bool,
    /// Petit écran avec le numéro du bureau virtuel, et son onglet.
    pub ilot_bureaux: bool,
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
    pub dock_couleur: Couleur,
    pub dock_opacite: u32,
    /// Ce qu'on voit derrière le fond (voir `Effet`).
    pub dock_effet: Effet,
    /// À quel point tout le fond s'efface, en %.
    pub dock_transparence: u32,
    /// Les icônes grossissent sous la souris.
    pub dock_loupe: bool,
    /// Montrer aussi chaque fenêtre réduite à droite du dock (comme macOS).
    pub dock_reduites: bool,
    pub dock_cote: DockCote,
    /// Le dock se cache et revient quand la souris touche le bord de l'écran.
    pub dock_auto: bool,
    /// Avec `dock_auto` : ne se masque que si une fenêtre est maximisée sur son écran.
    pub dock_auto_max: bool,
    /// Performances du PC entre la Corbeille et la zone de notification.
    pub dock_perf: bool,
    /// Mesures affichées (dock, îlot et widget).
    pub perf_mesures: Vec<crate::perf::Mesure>,
    /// Applis et dossiers gardés dans le dock (chemins ; un dossier finit par « \ »).
    pub dock_apps: Vec<String>,
    /// Nouvel utilisateur : le dock reprendra ses applis de la barre des tâches (reprise.rs).
    pub dock_a_remplir: bool,
    /// Celles qu'il a reprises, tant que la fenêtre d'accueil permet d'y renoncer.
    pub dock_repris: Vec<String>,
    /// Un clic sur un dossier du dock montre son contenu au-dessus ; sinon il s'ouvre dans l'Explorateur.
    pub dock_pile: bool,
    /// Le dossier Téléchargements est dans le dock.
    pub dock_telechargements: bool,
    /// Dossiers triés dans l'autre ordre : du plus récent au plus ancien, ou par nom pour les
    /// Téléchargements (« telechargements »).
    pub dock_tri_inverse: Vec<String>,
    /// Le dock remplace la barre des tâches de Windows (cachée tant que Ferrisdesk tourne).
    pub dock_barre: bool,
    /// État d'origine de la barre des tâches (pour la remettre exactement), 0 = inconnu.
    pub barre_etat_origine: u32,
    /// Quand le dock remplace la barre : le menu Démarrer s'ouvre à gauche ou au centre, selon
    /// la place de son icône.
    pub dock_menu_suit: bool,
    // --- Vue des applis (lanceur.rs) ---
    /// Le bouton Démarrer du dock ouvre notre vue des applis ; sinon, le menu de Windows.
    pub lanceur: bool,
    /// La touche Windows aussi.
    pub lanceur_touche: bool,
    pub lanceur_couleur: Couleur,
    pub lanceur_effet: Effet,
    pub lanceur_opacite: u32,
    /// À quel point tout le fond s'efface, en %.
    pub lanceur_transparence: u32,
    pub lanceur_taille: TailleIcones,
    /// Sa recherche trouve aussi les fichiers, les dossiers et les programmes hors du menu.
    pub lanceur_fichiers: bool,
    /// Y compris sur les lecteurs réseau.
    pub lanceur_reseau: bool,
    pub lanceur_web: MoteurWeb,
    /// Applis épinglées en haut, et groupes rangés parmi les autres applis.
    pub lanceur_epingles: Vec<String>,
    pub lanceur_groupes: Vec<crate::lanceur::Groupe>,
    /// Applis qu'on ne veut pas voir dans la liste.
    pub lanceur_masquees: Vec<String>,
    // --- Mode Mosaïque (mosaique.rs) ---
    pub mosaique: bool,
    /// Écart entre les fenêtres, en pixels à 100 %.
    pub mosaique_ecart: u32,
    /// Durée du glissement, en millisecondes (0 : aucun).
    pub mosaique_duree: u32,
    /// Un léger dépassement à l'arrivée.
    pub mosaique_rebond: bool,
    /// Un bord de la couleur de Windows autour de la fenêtre active.
    pub mosaique_bord: bool,
    /// Une nouvelle fenêtre s'ouvre sur l'écran de la souris, pas là où l'appli était la dernière fois.
    pub mosaique_souris: bool,
    /// Applis (nom du .exe) qu'on ne range jamais.
    pub mosaique_exclues: Vec<String>,
    /// Écrans (`Ecran::cle`) et bureaux virtuels (identifiant de Windows) où l'on ne range rien.
    /// Un nouveau est donc rangé.
    pub mosaique_sans_ecrans: Vec<String>,
    pub mosaique_sans_bureaux: Vec<String>,
    /// L'alignement de la barre des tâches avant qu'on y touche (voir demarrer.rs), 0 = intact.
    pub demarrer_origine: u32,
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
    /// La langue du clavier à côté du volume, s'il y en a plusieurs.
    pub dock_langue: bool,
    /// Un îlot sur chaque écran.
    pub ilot_tous_ecrans: bool,

    /// « Réglages de Ferrisdesk » dans le menu clic droit du bureau.
    pub menu_bureau: bool,
    /// Nos menus clic droit sont en verre dépoli ; sinon, les menus classiques de Windows.
    pub menus_verre: bool,
    /// La touche Impr écran ouvre la capture de Windows.
    pub impr_ecran: bool,
    /// Raccourcis clavier (voir raccourcis.rs). Ici, seulement ceux qui ont été changés ;
    /// `null` : l'action n'en a pas.
    pub raccourcis_actifs: bool,
    pub raccourcis: std::collections::BTreeMap<String, Option<crate::raccourcis::Touches>>,

    // --- Mises à jour ---
    /// Cherche une nouvelle version sur GitHub au démarrage, puis toutes les 6 heures.
    pub maj_auto: bool,

    // --- Widgets ---
    /// Calendrier .ics : un lien (https://, webcal://) ou un fichier.
    pub agenda_source: String,
    /// L'horloge affiche les secondes.
    pub widget_secondes: bool,
    /// Couleur des nouveaux widgets, effet et opacité de tous.
    pub widget_couleur: Couleur,
    pub widget_effet: Effet,
    pub widget_opacite: u32,
    /// À quel point tout le fond s'efface, en %.
    pub widget_transparence: u32,

    // --- Bureaux virtuels ---
    /// Leurs aperçus en direct, sur le bureau.
    pub bureaux_apercus: bool,
    /// Leur écran : vide pour le principal, `*` pour tous, sinon sa clé (voir ecrans.rs).
    pub bureaux_ecran: String,
    pub bureaux_cote: BureauxCote,
    /// Largeur d'un aperçu, en pixels à 100 %.
    pub bureaux_taille: u32,
    /// De combien ils sont tournés, en degrés.
    pub bureaux_angle: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            langue: Langue::Auto,
            au_dessus: false,
            rabat_plein_ecran: true,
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
            enclos_couleur: Couleur::Noir,
            enclos_opacite: 35,
            enclos_transparence: 0,
            enclos_verrou: false,
            enclos_dessiner: true,
            enclos_titre_masque: false,
            enclos_titre_survol: true,
            ilot: true,
            ilot_style: IlotStyle::Pilule,
            ilot_couleur: Couleur::Noir,
            ilot_position: IlotPosition::Centre,
            ilot_taille: 100,
            ilot_opacite: 100,
            ilot_effet: Effet::Teinte,
            ilot_transparence: 0,
            ilot_date: false,
            ilot_secondes: false,
            ilot_media: true,
            ilot_notifs: true,
            ilot_notif_annonce: true,
            ilot_batterie: true,
            ilot_temoin: true,
            ilot_molette: true,
            ilot_ligne: false,
            ilot_plein_ecran: true,
            ilot_auto: false,
            ilot_auto_max: true,
            remplace_volume: false,
            remplace_bulles: false,
            ilot_etagere: true,
            ilot_accueil: true,
            ilot_presse: true,
            presse_garder: false,
            presse_coller: true,
            presse_images: true,
            ilot_bulle_copie: true,
            ilot_son: true,
            pomodoro_travail: 25,
            pomodoro_pause: 5,
            ilot_discret: Vec::new(),
            ilot_apps: APPLIS_SYSTEME.iter().map(|s| s.to_string()).collect(),
            ilot_pilule_gauche: Vec::new(),
            ilot_pilule_droite: Vec::new(),
            ilot_demarrer: true,
            ilot_perf: false,
            ilot_meteo: false,
            ilot_maj: false,
            ilot_bureaux: true,
            maj_masquees: Vec::new(),
            meteo_ville: String::new(),
            meteo_lat: 0.0,
            meteo_lon: 0.0,
            dock: true,
            dock_taille: 48,
            dock_couleur: Couleur::Noir,
            dock_opacite: 62,
            dock_effet: Effet::Teinte,
            dock_transparence: 0,
            dock_loupe: true,
            dock_reduites: true,
            dock_auto: false,
            dock_auto_max: false,
            dock_perf: false,
            perf_mesures: crate::perf::MESURES.to_vec(),
            dock_apps: Vec::new(),
            dock_a_remplir: false,
            dock_repris: Vec::new(),
            dock_pile: true,
            dock_telechargements: true,
            dock_tri_inverse: Vec::new(),
            dock_cote: DockCote::Bas,
            dock_barre: false,
            barre_etat_origine: 0,
            dock_menu_suit: false,
            lanceur: true,
            lanceur_touche: false,
            lanceur_couleur: Couleur::Noir,
            lanceur_effet: Effet::VerreDepoli,
            lanceur_opacite: 45,
            lanceur_transparence: 0,
            lanceur_taille: TailleIcones::Moyenne,
            lanceur_fichiers: true,
            lanceur_reseau: true,
            lanceur_web: MoteurWeb::Google,
            lanceur_epingles: Vec::new(),
            lanceur_groupes: Vec::new(),
            lanceur_masquees: Vec::new(),
            mosaique: false,
            mosaique_ecart: 8,
            mosaique_duree: 280,
            mosaique_rebond: true,
            mosaique_bord: true,
            mosaique_souris: true,
            mosaique_exclues: Vec::new(),
            mosaique_sans_ecrans: Vec::new(),
            mosaique_sans_bureaux: Vec::new(),
            demarrer_origine: 0,
            corbeille_cachee: false,
            dock_tous_ecrans: true,
            dock_par_ecran: false,
            dock_apps_ecran: Default::default(),
            dock_fenetres_ecran: true,
            dock_apercus: true,
            dock_pastilles: true,
            dock_heure: true,
            dock_zone: true,
            dock_langue: true,
            ilot_tous_ecrans: true,
            menu_bureau: true,
            menus_verre: true,
            impr_ecran: true,
            raccourcis_actifs: true,
            raccourcis: Default::default(),
            maj_auto: true,
            agenda_source: String::new(),
            widget_secondes: true,
            widget_couleur: Couleur::Noir,
            widget_effet: Effet::VerreDepoli,
            widget_opacite: 35,
            widget_transparence: 0,
            bureaux_apercus: false,
            bureaux_ecran: String::new(),
            bureaux_cote: BureauxCote::Droite,
            bureaux_taille: 240,
            bureaux_angle: 14,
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

/// Réglages enregistrés par une version précédente, remis au format actuel.
fn migrer(mut v: serde_json::Value) -> serde_json::Value {
    let Some(o) = v.as_object_mut() else { return v };
    // « Translucide » était du noir à 55 % : l'opacité, à côté, fait la même chose.
    for (couleur, opacite) in [("ilot_couleur", "ilot_opacite"), ("dock_couleur", "dock_opacite")] {
        if o.get(couleur).is_some_and(|c| c == "translucide") {
            let a = o.get(opacite).and_then(|a| a.as_u64()).unwrap_or(100);
            o.insert(couleur.into(), "sombre".into());
            o.insert(opacite.into(), (a * 55 / 100).into());
        }
    }
    // Les widgets suivaient l'effet et l'opacité des enclos.
    for (widget, enclos, ancien) in [("widget_effet", "enclos_effet", "fences_effet"), ("widget_opacite", "enclos_opacite", "fences_opacite")] {
        if let (None, Some(x)) = (o.get(widget), o.get(enclos).or(o.get(ancien)).cloned()) {
            o.insert(widget.into(), x);
        }
    }
    // Les épinglées de la vue des applis étaient le premier groupe.
    if !o.contains_key("lanceur_epingles") {
        let premier = o.get_mut("lanceur_groupes").and_then(|g| g.as_array_mut()).filter(|g| !g.is_empty()).map(|g| g.remove(0));
        if let Some(a) = premier.and_then(|mut g| g.get_mut("applis").map(|a| a.take())) {
            o.insert("lanceur_epingles".into(), a);
        }
    }
    v
}

/// Des réglages écrits par n'importe quelle version jusqu'à celle-ci.
pub fn depuis(v: serde_json::Value) -> Option<Config> {
    serde_json::from_value::<Config>(migrer(v)).ok().map(Config::clamped)
}

pub fn lire(p: &std::path::Path) -> Option<Config> {
    depuis(serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?)
}

fn load() -> Config {
    if let Some(c) = lire(&path()) {
        return c;
    }
    let mut c = neuf();
    c.accueil_fait = path().exists(); // fichier illisible : pas un nouvel utilisateur pour autant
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
    c.dock_a_remplir = !c.accueil_fait;
    save(&c);
    c
}

/// Raccourcis système de l'onglet Applis de l'îlot.
pub const APPLIS_SYSTEME: [&str; 7] = ["sys:calc", "sys:taskmgr", "sys:desktop", "sys:explorer", "sys:terminal", "sys:capture", "sys:settings"];

impl Config {
    fn clamped(mut self) -> Self {
        self.ilot_maj &= !crate::magasin::oui();
        self.taille_ouvert = self.taille_ouvert.clamp(OUVERT_MIN, OUVERT_MAX);
        self.taille_ferme = self.taille_ferme.clamp(FERME_MIN, FERME_MAX);
        self.enclos_opacite = self.enclos_opacite.min(100);
        self.widget_opacite = self.widget_opacite.min(100);
        self.lanceur_opacite = self.lanceur_opacite.min(100);
        for t in [&mut self.enclos_transparence, &mut self.widget_transparence, &mut self.lanceur_transparence, &mut self.ilot_transparence, &mut self.dock_transparence] {
            *t = (*t).min(100);
        }
        self.mosaique_ecart = self.mosaique_ecart.min(40);
        self.mosaique_duree = self.mosaique_duree.min(800);
        self.bureaux_taille = self.bureaux_taille.clamp(140, 420);
        self.bureaux_angle = self.bureaux_angle.min(35);
        self.ilot_taille = self.ilot_taille.clamp(70, 160);
        self.ilot_opacite = self.ilot_opacite.min(100);
        self.pomodoro_travail = self.pomodoro_travail.clamp(5, 90);
        self.pomodoro_pause = self.pomodoro_pause.clamp(1, 30);
        self.dock_taille = self.dock_taille.clamp(28, 96);
        self.dock_opacite = self.dock_opacite.min(100);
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

fn cell() -> &'static Mutex<Arc<Config>> {
    static C: OnceLock<Mutex<Arc<Config>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Arc::new(load())))
}

/// Les réglages actuels (partagés, pas recopiés : chaque image dessinée les lit).
pub fn get() -> Arc<Config> {
    cell().lock().map(|c| c.clone()).unwrap_or_default()
}

/// Relit le fichier (une sauvegarde vient de le remplacer).
pub fn recharger() {
    let n = Arc::new(load());
    if let Ok(mut c) = cell().lock() {
        *c = n;
    }
}

/// Change les réglages et les enregistre.
///
/// Un changement à la fois, mais `f` peut lire les réglages (même sans le voir : `tr` lit la
/// langue). Leur verrou n'est donc pas tenu pendant ce temps, sinon le programme s'attendrait
/// lui-même.
pub fn update(f: impl FnOnce(&mut Config)) {
    static UN_SEUL: Mutex<()> = Mutex::new(());
    let Ok(_un) = UN_SEUL.lock() else { return };
    let mut n = Config::clone(&get());
    f(&mut n);
    let n = Arc::new(n.clamped());
    if let Ok(mut c) = cell().lock() {
        *c = n.clone();
    }
    save(&n);
}

/// Remet les réglages par défaut. Ce que l'utilisateur a rangé ou ajouté (applis gardées,
/// ville, agenda...) n'est pas un réglage : on le garde. L'état d'origine de la barre des
/// tâches aussi, sinon on ne saurait plus la remettre.
pub fn reset() {
    update(|c| {
        let a = std::mem::take(c);
        *c = Config {
            accueil_fait: true,
            barre_etat_origine: a.barre_etat_origine,
            demarrer_origine: a.demarrer_origine,
            corbeille_cachee: a.corbeille_cachee,
            dock_apps: a.dock_apps,
            dock_tri_inverse: a.dock_tri_inverse,
            dock_apps_ecran: a.dock_apps_ecran,
            dock_par_ecran: a.dock_par_ecran,
            ilot_apps: a.ilot_apps,
            ilot_pilule_gauche: a.ilot_pilule_gauche,
            ilot_pilule_droite: a.ilot_pilule_droite,
            ilot_discret: a.ilot_discret,
            maj_masquees: a.maj_masquees,
            lanceur_epingles: a.lanceur_epingles,
            lanceur_groupes: a.lanceur_groupes,
            lanceur_masquees: a.lanceur_masquees,
            meteo_ville: a.meteo_ville,
            meteo_lat: a.meteo_lat,
            meteo_lon: a.meteo_lon,
            agenda_source: a.agenda_source,
            ..neuf()
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lire les réglages pendant qu'on les change ne bloque pas le programme.
    /// (LOCALAPPDATA doit désigner un dossier d'essai.)
    #[test]
    #[ignore]
    fn lire_en_changeant() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            update(|c| c.meteo_ville = format!("{} {}", tr("Ville", "City"), get().dock_taille));
            let _ = tx.send(get().meteo_ville.clone());
        });
        let v = rx.recv_timeout(std::time::Duration::from_secs(3)).expect("bloqué");
        assert!(v.ends_with(&get().dock_taille.to_string()));
    }

    /// Un fichier de la 0.2.7 garde son aspect : couleurs, widgets, « translucide ».
    #[test]
    fn reglages_d_avant() {
        let lire = |t: &str| serde_json::from_value::<Config>(migrer(serde_json::from_str(t).unwrap())).unwrap().clamped();
        let c = lire(r#"{"ilot_couleur": "translucide", "ilot_opacite": 90, "dock_couleur": "noir", "dock_opacite": 62, "enclos_effet": "verre_transparent", "enclos_opacite": 20}"#);
        assert_eq!((c.ilot_couleur, c.ilot_opacite), (Couleur::Noir, 49));
        assert_eq!((c.dock_couleur, c.dock_opacite), (Couleur::Noir, 62));
        assert_eq!((c.widget_effet, c.widget_opacite), (Effet::VerreTransparent, 20));
        // Déjà réglés à part : on n'y touche plus.
        let c = lire(r#"{"enclos_effet": "flou", "widget_effet": "teinte", "widget_opacite": 70}"#);
        assert_eq!((c.enclos_effet, c.widget_effet, c.widget_opacite), (Effet::Flou, Effet::Teinte, 70));
        let c = lire(r#"{"lanceur_groupes": [{"nom": "Haut", "applis": ["a", "b"]}, {"nom": "Jeux", "applis": ["c"]}]}"#);
        assert_eq!((c.lanceur_epingles.concat(), c.lanceur_groupes.len(), c.lanceur_groupes[0].nom.as_str()), ("ab".into(), 1, "Jeux"));
        // Ce qu'on enregistre se relit.
        let v = serde_json::to_value(Config { dock_couleur: Couleur::Bleu, ..Default::default() }).unwrap();
        assert_eq!(serde_json::from_value::<Config>(migrer(v)).unwrap().dock_couleur, Couleur::Bleu);
    }

    /// Nouvel utilisateur, utilisateur d'avant l'accueil, fichier illisible. Lancé avec un
    /// LOCALAPPDATA d'essai : `cargo test premier_lancement -- --ignored`
    #[test]
    #[ignore]
    fn premier_lancement() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = std::fs::remove_file(path());
        let c = load();
        assert!(!c.accueil_fait && c.rabat && c.ilot && c.dock);
        assert!(!c.enclos_double_clic && !c.ilot_presse && !c.dock_barre && c.dock_a_remplir);
        // Pas encore validé : l'accueil revient au lancement suivant.
        assert!(!load().accueil_fait);
        // Un fichier d'une version précédente : pas d'accueil, et ses choix sont gardés.
        std::fs::write(path(), r#"{"ilot_presse": true, "enclos_double_clic": true, "dock_barre": true}"#).unwrap();
        let c = load();
        assert!(c.accueil_fait && c.rabat && c.ilot_presse && c.enclos_double_clic && c.dock_barre && !c.dock_a_remplir);
        std::fs::write(path(), "pas du json").unwrap();
        let c = load();
        assert!(c.accueil_fait && !c.dock_a_remplir);
        let _ = std::fs::remove_file(path());
    }
}
