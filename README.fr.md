<p align="center">
  <img src="assets/icon-512.png" alt="Ferrisdesk" width="128">
</p>

<h1 align="center">Ferrisdesk</h1>

<p align="center">
  <b>Ton bureau Windows, en Rust.</b><br>
  Un coin qui se replie, des enclos de verre pour tes icônes, un îlot, un dock et des widgets — dans une petite appli native.
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="https://ganonduff.github.io/ferrisdesk/">Site web</a>
</p>

<p align="center">
  <img src="docs/img/desktop.png" alt="Un bureau avec Ferrisdesk : enclos en verre clair, rabat ouvert, îlot, deux widgets et le dock">
  <br><sub>Image dessinée par le code de Ferrisdesk, avec des applis, des fichiers et un fond inventés.</sub>
</p>

---

Ferrisdesk est une boîte à outils de bureau pour **Windows 10 / 11**, écrite en Rust avec l'API Win32 brute
(aucune bibliothèque d'interface : tout est dessiné à la main dans des fenêtres transparentes). Elle est
**compatible avec la plupart des fonds d'écran animés** : le dos du coin replié affiche ton fond d'écran **en direct**.

> **État : version de départ (0.2).** Elle tourne tous les jours chez l'auteur, mais il reste des aspérités.
> Les retours et les tickets sont les bienvenus.

## Ce qu'il y a dedans

| Fonction | Ce qu'elle fait |
|---|---|
| **Rabat** | Replie un coin du bureau pour y ranger des fichiers. Le dos du rabat montre ton fond d'écran **en direct**, même animé. Glisse des fichiers sur le coin pour les ranger : chacun reste où tu le poses. |
| **Enclos** | Des cadres en verre posés sur le bureau, qui regroupent tes icônes. Un enclos « groupe » garde ses fichiers dans son propre dossier ; un enclos « dossier » montre un dossier existant (Téléchargements…). Double-clic sur le titre pour le replier, double-clic sur le bureau vide pour cacher les enclos (et les icônes), règles de tri, dessine un rectangle pour en créer un (ou un widget). Clic droit sur une icône : le menu complet de Windows. Chaque enclos a sa police de titre, sa taille, son style et son alignement, et peut masquer sa barre de titre. Verre dépoli, verre clair, Mica ou plein. |
| **Îlot** | Une pilule, une encoche ou une barre en haut de l'écran : notifications, heure, morceau en cours, batterie, minuteur. Un clic ouvre des onglets : Heure (calendrier et agenda), Lecture (média + volume), Applis, Notifications (celles de Windows : lire, ouvrir, effacer), Minuteur (compte à rebours, Pomodoro, chronomètre), Étagère (fichiers déposés dessus), Presse-papiers, Contrôles (Wi-Fi, Bluetooth, mode sombre, luminosité, capture, verrouillage). Météo et performances du PC en option. Il peut remplacer la barre de volume et les bulles de notification de Windows, et se masquer quand une fenêtre est maximisée. |
| **Dock** | Un dock à la macOS : applis gardées, Téléchargements et Corbeille, puis applis ouvertes avec un point (dans l'ordre d'ouverture, comme la barre des tâches), icônes déplaçables à la souris, effet loupe, aperçu des fenêtres au survol, pastilles (non lus, attention), un dock par écran. Clic droit sur une appli : ses éléments récents et les commandes natives de la fenêtre ; la Corbeille montre sa vraie icône vide ou pleine et peut être vidée, restaurée ou cachée du bureau. Il peut se masquer toujours, ou seulement si une fenêtre est maximisée. Il peut **remplacer la barre des tâches** de Windows — il héberge alors lui-même la **zone de notification** (icônes des applis, réseau, volume, heure). |
| **Widgets** | Horloge analogique ou numérique, calendrier avec les événements d'un fichier ou lien `.ics`, mémo à cocher, performances du PC. |
| **Mises à jour de tes applis** | Un onglet de l'îlot liste les mises à jour de tes applis installées (par winget), à installer une par une ou toutes ensemble dans un terminal visible, à masquer si tu n'en veux pas, et dit si Windows Update en a en attente. Il ne cherche que quand tu l'ouvres. |
| **Performances** | CPU, GPU, RAM, VRAM, températures (celle du CPU, si la carte mère ne la donne pas à Windows, est lue dans LibreHardwareMonitor, Core Temp, HWiNFO ou MSI Afterburner quand l'un d'eux est ouvert), vitesses de téléchargement et d'envoi, avec de petites icônes animées — dans le dock, l'îlot ou un widget. Tu choisis quoi afficher. |
| **Réglages** | Une fenêtre en verre dépoli avec des onglets, en français et en anglais. |
| **Mises à jour** | Cherche les releases GitHub au démarrage puis toutes les 6 heures (désactivable), et installe une nouvelle version en un clic après avoir vérifié sa somme SHA-256. |

## Compiler

1. Installe Rust depuis <https://rustup.rs> (chaîne **MSVC** par défaut). Si les « Build Tools » de Visual Studio
   manquent, rustup les propose ; il faut la charge de travail **Développement Desktop en C++**
   (elle apporte le linker et le SDK Windows qui intègre l'icône).
2. Dans ce dossier :

   ```powershell
   cargo build --release
   ```

3. Lance `target\release\ferrisdesk.exe`. Une icône apparaît dans la zone de notification ; son menu ouvre les réglages.

Configuration requise : **Windows 10 version 2004 ou plus récent** (la fenêtre est exclue de la capture d'écran),
**Windows 11 recommandé** (sur Windows 10, une bordure jaune peut apparaître autour de l'écran quand le rabat est ouvert).

## Utilisation

| Action | Résultat |
|---|---|
| Survoler le coin | Le rabat se soulève un peu |
| Tirer le coin vers le bas / la gauche | Ouvre ou referme la réserve ; le rabat suit la souris |
| Déposer des fichiers sur le coin | Ils vont dans la réserve |
| Double-clic sur un élément | L'ouvre |
| Glisser un élément hors de la zone sombre | Le pose sur le bureau, dans un enclos, un dossier ou une appli, là où tu le lâches |
| Premier lancement | Une fenêtre d'accueil demande quoi activer. `ferrisdesk.exe --accueil` la rouvre |
| Ctrl + glisser une appli de l'îlot | La déplace, dans l'onglet Applis ou autour de l'heure |
| Icône de la zone de notification | Clic gauche : ouvre / ferme le rabat. Clic droit : dossier de la réserve, enclos, îlot, dock, remplacement de la barre des tâches, réglages, quitter |

Les fichiers sont réellement déplacés dans `%LOCALAPPDATA%\Ferrisdesk\Reserve`. Si l'app se ferme, rien n'est perdu.
Les déplacements passent par le shell Windows : **Ctrl+Z dans l'Explorateur** les annule, et les doublons sont renommés au lieu d'être écrasés.
Les enclos vivent dans `%LOCALAPPDATA%\Ferrisdesk\Enclos`. Quand Ferrisdesk se ferme **ou plante**, leurs fichiers reviennent sur le bureau
et la barre des tâches de Windows réapparaît ; au lancement suivant, ils reprennent leur place. Les enclos liés à un dossier ne bougent pas.

Si Ferrisdesk se ferme tout seul, `%LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log` dit pourquoi
(erreur interne, plantage, ou fermeture normale).

## Comment ça marche (en bref)

- **Fonds animés.** La fenêtre **ne s'attache pas** à la couche du fond d'écran (WorkerW), où dessinent les fonds animés.
  C'est une fenêtre transparente gardée juste au-dessus du bureau, et **exclue de la capture d'écran**
  (`SetWindowDisplayAffinity`). Pendant que le coin est survolé ou ouvert, l'app capture la zone avec
  **Windows.Graphics.Capture** — elle est invisible pour la capture, donc elle obtient ce qu'il y a *dessous* : le fond animé.
- **Zone de notification.** Les applis envoient leurs icônes à la fenêtre nommée `Shell_TrayWnd`. Ferrisdesk en crée une
  devant celle de l'Explorateur, lit chaque message, puis le transmet tel quel — l'Explorateur garde donc toutes ses icônes
  et rien n'est perdu si Ferrisdesk s'arrête. C'est la méthode des barres des tâches de remplacement.
- **Barre des tâches.** Quand le dock la remplace, la barre de Windows est cachée (et remise exactement comme avant quand tu
  décoches l'option ou que tu quittes). Si Ferrisdesk plante ou est tué,
  un petit gardien (un deuxième `ferrisdesk.exe`, sans fenêtre) s'en charge.

```
src/main.rs      fenêtre principale, souris, glisser-déposer, menus, zone de notification
src/capture.rs   capture en direct (Direct3D 11 + Windows.Graphics.Capture)
src/render.rs    rendu logiciel : pli, icônes, texte (BGRA prémultiplié)
src/stash.rs     dossier de la réserve, déplacements, icônes, démarrage auto, dossier de données
src/enclos.rs    enclos : cadres de verre d'icônes sur le bureau
src/ilot.rs      l'îlot
src/bulles.rs    volume et bulles de Windows repris par l'îlot
src/notifs.rs    les notifications de Windows, lues pour l'îlot
src/dessins.rs   les icônes dessinées des raccourcis système
src/dock.rs      le dock (et le remplacement de la barre des tâches)
src/gardien.rs   remet Windows comme avant à la fermeture ou après un plantage
src/trayhost.rs  hôte de la zone de notification
src/widgets.rs   horloge, calendrier, mémo, performances
src/sysinfo.rs   mesures du PC et météo ; src/perf.rs les dessine
src/capteurs.rs  température du CPU lue dans un logiciel de capteurs
src/glisser.rs   réception des glisser-déposer (l'icône suit la souris)
src/update.rs    mises à jour depuis les releases GitHub
src/vitrine.rs   dessine l'image ci-dessus (tests seulement)
src/reglages.rs  fenêtre de réglages
assets/          icône (make_icon.py la dessine : Python pur, sans dépendance)
docs/            le site GitHub Pages
```

## Limites connues

- Le rabat fonctionne sur l'écran principal pour l'instant ; docks et îlots existent sur chaque écran.
- Le rendu se fait sur le processeur : quelques pourcents d'un cœur quand le rabat est ouvert (fond animé).
- Si le rabat disparaît derrière le bureau (selon la version de Windows et ton programme de fonds animés), active
  **Toujours au-dessus des fenêtres** dans Réglages → Général.
- `Win+D` peut masquer le rabat sur certaines versions de Windows : clique l'icône de notification pour le faire revenir.

## À propos du nom

*Ferris* est la mascotte non officielle de la communauté Rust ; *desk*, c'est le bureau. Ferrisdesk est un projet personnel
indépendant, **sans lien avec le projet Rust ni la Rust Foundation**. Ferrisdesk lit seulement ce que Windows affiche à l'écran.

## Licence

**Gratuit pour un usage personnel et non commercial. Tous les autres droits sont réservés.** Tu peux utiliser les versions
publiées ici, lire le code et le compiler pour toi, mais pas vendre ni redistribuer Ferrisdesk, ni réutiliser son code,
sans permission. Le texte complet est dans [LICENSE](LICENSE).
