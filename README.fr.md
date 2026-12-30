<p align="center">
  <img src="assets/icon-512.png" alt="Ferrisdesk" width="128">
</p>

<h1 align="center">Ferrisdesk</h1>

<p align="center">
  <b>Range et personnalise ton bureau Windows.</b><br>
  Des groupes d'icônes, un dock, un îlot en haut de l'écran, une vue des applis, une mosaïque de fenêtres, des widgets et un coin qui se replie pour tes fichiers.
</p>

<p align="center">
  <a href="https://github.com/Ganonduff/ferrisdesk/releases/latest"><b>Télécharger</b></a> ·
  <a href="https://ganonduff.github.io/ferrisdesk/">Site web</a> ·
  <a href="https://buymeacoffee.com/ferrisdesk">☕ Offrir un café</a> ·
  <a href="README.md">English</a>
</p>

<p align="center">
  <a href="https://ganonduff.github.io/ferrisdesk/#video"><img src="docs/img/demo-fr.webp" width="800" alt="Ferrisdesk en action : l’îlot, le rabat, la vue des applis et la mosaïque"></a>
  <br><b><a href="https://ganonduff.github.io/ferrisdesk/#video">▶ Voir la vidéo (36 s)</a></b>
  <br><sub>Le vrai dessin de Ferrisdesk, sur un bureau inventé. Les fenêtres d'applis sont fictives.</sub>
</p>

Ferrisdesk est une appli pour Windows 10 et 11, écrite en Rust. Tu actives seulement les parties que tu veux, et
Windows redevient comme avant quand tu la quittes. Elle est compatible avec la plupart des fonds d'écran animés.

C'est une version de départ (0.2), faite par une seule personne. Si quelque chose ne marche pas,
[ouvre un ticket](https://github.com/Ganonduff/ferrisdesk/issues).

## Installer

1. Télécharge `ferrisdesk.exe` depuis la [dernière version](https://github.com/Ganonduff/ferrisdesk/releases/latest) et mets-le dans un dossier que tu garderas.
2. Lance-le. Il n'y a pas d'installateur. SmartScreen peut afficher un avertissement, car le fichier n'est pas signé : *Informations complémentaires* → *Exécuter quand même*.
3. Choisis ce que tu veux activer dans la fenêtre d'accueil.

Il te faut Windows 10 version 2004 ou plus récent, en 64 bits. Windows 11 est préférable : sous Windows 10, certains
effets de verre manquent, et une bordure jaune peut apparaître autour de l'écran quand le rabat est ouvert.

**Pour l'enlever :** dans Réglages → Général, décoche *Démarrer avec Windows* et *Menu clic droit du bureau*. Fais un
clic droit dans le rabat ouvert et choisis *Tout remettre sur le bureau*. Quitte ensuite avec l'icône près de l'horloge,
puis supprime `ferrisdesk.exe` et le dossier `%LOCALAPPDATA%\Ferrisdesk`.

## Ce que ça fait

### Enclos (groupes d'icônes)

- Un enclos est un cadre sur le bureau qui contient des icônes. Un enclos *groupe* a ses propres fichiers ; un enclos *dossier* montre un dossier existant.
- Dessine un rectangle sur le bureau vide pour en créer un.
- Les nouveaux fichiers du bureau peuvent être rangés dans les enclos selon leur type.
- Double-clic sur un titre pour replier l'enclos. Double-clic sur le bureau vide pour tous les cacher.
- Chaque enclos peut avoir sa couleur et son style de titre.
- Un enclos peut avoir des onglets, chacun avec ses fichiers ou son dossier : clique sur le + de sa barre de titre. Glisse un fichier sur un onglet pour l'ouvrir.

### Dock

- Montre les applis que tu gardes et celles qui sont ouvertes, sur chaque écran, avec un aperçu des fenêtres et le nombre de messages non lus.
- Se met en bas, en haut, à gauche ou à droite de l'écran.
- Garde aussi des dossiers. Un clic montre ce qu'il y a dedans, à côté du dock. Dépose un fichier sur un dossier pour l'y déplacer.
- Dépose un fichier sur une appli pour l'ouvrir avec elle. Attends dessus pour faire venir sa fenêtre et y lâcher le fichier.
- Au premier lancement, il reprend les applis épinglées à ta barre des tâches, dans le même ordre.
- Peut remplacer la barre des tâches de Windows. Il affiche alors la zone de notification, la langue du clavier et l'heure, et le menu Démarrer peut s'ouvrir du côté de son icône.
- Peut se cacher tout le temps, ou seulement si une fenêtre est maximisée.
- Couleur, effet de verre (dépoli, clair, Mica), opacité et transparence au choix, comme l'îlot, les enclos et les widgets.

### Vue des applis

<img src="docs/img/apps-fr.webp" width="700" alt="La vue des applis">

- Le bouton Démarrer du dock montre toutes tes applis dans un grand panneau, avec une recherche. Elle trouve aussi tes fichiers, tes dossiers et les programmes absents du menu, lecteurs réseau compris. Les petites fautes de frappe passent, un calcul comme `125*1,2` montre son résultat, et `Ctrl + Entrée` cherche sur le web dans ton navigateur. Une option rend le menu Démarrer de Windows.
- Épingle tes applis préférées en haut.
- Fais glisser une appli sur une autre pour les ranger dans un groupe, et donne-lui un nom.
- Contient aussi l'Explorateur, les paramètres et l'alimentation (veille, redémarrer, arrêter…).
- Couleur, effet de verre, opacité et taille des icônes au choix. La touche Windows peut l'ouvrir aussi.

### Mosaïque

<img src="docs/img/tiling-fr.webp" width="700" alt="Quatre fenêtres en mosaïque">

- Un mode à activer si tu veux : les fenêtres ouvertes se partagent l'écran sans se recouvrir. Une nouvelle fenêtre prend la moitié de la place de celle qui est active, et les autres glissent pour lui laisser la place.
- Tire une fenêtre par son titre pour la poser ailleurs, ou tire un bord pour changer le partage. Tout se fait aussi au clavier.
- Avec plusieurs écrans, une appli s'ouvre sur celui où est la souris (au choix).
- Choisis sur quels écrans et quels bureaux de Windows l'activer. Ailleurs, les fenêtres restent libres.
- Vitesse, rebond, écart entre les fenêtres et applis à laisser libres au choix. Quand tu arrêtes le mode, les fenêtres retournent où elles étaient.

### Îlot

- Une petite barre en haut de l'écran avec l'heure, les notifications, le morceau en cours et, si tu veux, la météo.
- Un clic ouvre un résumé : la météo, ton prochain rendez-vous, le morceau en cours, la dernière notification et ta dernière copie. Clique sur une ligne pour en voir plus.
- Des onglets pour le calendrier, la lecture et le volume de chaque appli, le minuteur et le Pomodoro, l'historique du presse-papiers, une étagère pour tes fichiers et des réglages rapides (Wi-Fi, Bluetooth, luminosité…).
- Historique du presse-papiers (textes, images, fichiers) : cherche, épingle ce qui te sert souvent, et colle d'un clic ou avec Entrée. Une nouvelle capture d'écran attend sous l'îlot, prête à être glissée dans une discussion ou un dossier.
- Montre un signe quand une appli se sert de ton micro ou de ta caméra. Son nom est sous la souris.
- Peut remplacer la barre de volume et les bulles de notification de Windows.
- Garde tes applis préférées : dans la vue des applis, clic droit → *Épingler sur l'îlot*.
- Liste les mises à jour de tes applis (par winget) et installe celles que tu choisis dans un terminal visible.

### Bureaux virtuels

- L'îlot montre le numéro du bureau où tu es. Un clic montre tous tes bureaux, avec leurs fenêtres en direct : va sur l'un d'eux, ajoute-en ou ferme-en un.
- Si tu veux, jusqu'à quatre bureaux s'affichent en direct sur le fond d'écran, à gauche ou à droite, légèrement tournés, sur l'écran de ton choix ou sur tous. Un clic y va.

### Widgets

- Horloge, calendrier (avec les événements d'un fichier ou d'un lien `.ics`), mémo à cocher et performances du PC.

### Rabat

- Replie un coin du bureau pour garder des fichiers dessous. Dépose des fichiers sur le coin pour les y mettre.
- Le dos du rabat montre ton fond d'écran en direct, même animé.
- Il peut rester au-dessus de tes fenêtres, et se cacher pendant les jeux et vidéos en plein écran.

### Raccourcis clavier

Ils marchent dans toutes les applis. Tu peux changer ou enlever chacun d'eux dans Réglages → Raccourcis.

| Touches | Ce que ça fait |
|---|---|
| `Win + Alt + E` | Fait passer les enclos et les widgets devant tes fenêtres. Un clic à côté ou Échap les remet à leur place. |
| `Win + Alt + X` | Cache ou montre les enclos. |
| `Win + Alt + C` | Ouvre ou ferme le rabat, devant tes fenêtres. |
| `Win + Alt + I` | Ouvre l'îlot. |
| `Win + Alt + A` | Ouvre les notifications dans l'îlot. |
| `Win + Alt + V` | Ouvre l'historique du presse-papiers dans l'îlot : tape pour chercher, Entrée pour coller. |
| `Win + Alt + S` | Ouvre la vue des applis. |
| `Win + Alt + O` | Ouvre les réglages. |
| `Win + Alt + Espace` | Active ou arrête la mosaïque. |

Pendant la mosaïque :

| Touches | Ce que ça fait |
|---|---|
| `Ctrl + Win + Alt + flèches` | Passe à la fenêtre voisine. |
| `Win + Alt + Maj + flèches` | Déplace la fenêtre. |
| `Win + Alt + Entrée` | Donne tout l'espace à la fenêtre, ou la remet à sa place. |
| `Win + Alt + Maj + R` | Met deux fenêtres côte à côte, ou l'une sur l'autre. |
| `Win + Alt + Maj + F` | Sort la fenêtre de la mosaïque, ou l'y remet. |

### Performances du PC

- Processeur, carte graphique, mémoire, températures et vitesse du réseau, en jauges rondes, dans le dock, l'îlot ou un widget.
- Si Windows ne peut pas lire la température du processeur, Ferrisdesk la prend dans LibreHardwareMonitor, Core Temp, HWiNFO ou MSI Afterburner quand l'un d'eux est ouvert.

### Sauvegarde

Réglages → Général enregistre tes réglages, tes enclos, tes widgets et ton dock dans un seul fichier. Tu peux le restaurer après une réinstallation ou sur un autre PC ; sur un PC neuf, la fenêtre d'accueil le propose aussi.

- Tes fichiers n'y sont pas. Copie-les à part, y compris ceux des enclos et du rabat.
- Après une restauration, les fichiers du bureau retournent dans l'enclos où ils étaient, s'ils ont le même nom.
- L'état d'avant la restauration est gardé : tu peux y revenir.
- Le fichier contient aussi ta ville, le lien de ton agenda et le texte de tes mémos : garde-le pour toi.

Toute l'appli est en français et en anglais.

## Tes fichiers

- Les fichiers d'un enclos groupe sont déplacés dans `%LOCALAPPDATA%\Ferrisdesk\Enclos`. Quand Ferrisdesk se ferme ou plante, ils reviennent sur le bureau, puis reprennent leur place au lancement suivant.
- Les fichiers du rabat sont dans `%LOCALAPPDATA%\Ferrisdesk\Reserve`. Ils y restent quand Ferrisdesk est fermé.
- Un enclos dossier ne déplace jamais rien.
- Ctrl+Z dans l'Explorateur annule un déplacement. Un fichier du même nom est renommé, jamais écrasé.

Si Ferrisdesk se ferme tout seul, `%LOCALAPPDATA%\Ferrisdesk\ferrisdesk.log` dit pourquoi.

**Historique du presse-papiers :** gardé en mémoire seulement, sauf ce que tu épingles, chiffré pour ton compte Windows dans `%LOCALAPPDATA%\Ferrisdesk\Copies`. Une option y garde aussi le reste. Les copies que les gestionnaires de mots de passe marquent comme privées sont ignorées. Une image que tu glisses ailleurs ou que tu ouvres devient un fichier ordinaire dans son dossier `Images`, effacé à un démarrage suivant quand il a plus d'un jour.

## Ce qui va en ligne

- **Mises à jour de Ferrisdesk :** il interroge GitHub au démarrage, puis toutes les 6 heures. Tu peux le désactiver. Rien ne s'installe sans ton clic, et la somme SHA-256 du fichier est vérifiée avant.
- **Météo**, si tu l'actives : la position de ta ville est envoyée à open-meteo.com.
- **Agenda**, si tu ajoutes un lien : Ferrisdesk le télécharge directement.
- **Mises à jour des applis**, si tu t'en sers : ce sont winget et Windows Update qui cherchent.

Il n'y a ni compte ni suivi.

## Bon à savoir

- Le rabat ne marche que sur l'écran principal. Le dock et l'îlot marchent sur tous.
- Le menu Démarrer s'ouvre là où Windows le place, même si le dock est en haut ou sur un côté.
- Le dessin est fait par le processeur : compte quelques pour cent d'un cœur quand le rabat est ouvert sur un fond animé.
- Si le rabat disparaît derrière le bureau, active *Toujours au-dessus des fenêtres* dans Réglages → Rabat.
- `Win+D` peut cacher le rabat sur certaines versions de Windows. Clic droit sur l'icône près de l'horloge → *Ouvrir le rabat* pour le ramener.
- `ferrisdesk.exe --accueil` rouvre la fenêtre d'accueil.

## Le compiler toi-même

Il te faut [Rust](https://rustup.rs) (version MSVC) et la charge de travail *Développement Desktop en C++* des Build Tools de Visual Studio.

```powershell
git clone https://github.com/Ganonduff/ferrisdesk
cd ferrisdesk
cargo build --release
```

Le programme est `target\release\ferrisdesk.exe`.

<details>
<summary>Comment le code fonctionne</summary>

Ferrisdesk utilise directement l'API Win32, sans bibliothèque d'interface. Les noms et les commentaires du code sont en français.

- **Fond d'écran en direct sur le rabat.** Le rabat est une fenêtre transparente au-dessus du bureau, exclue de la capture d'écran (`SetWindowDisplayAffinity`). Quand il est ouvert, l'appli capture cette zone avec Windows.Graphics.Capture : elle obtient donc ce qu'il y a sous le rabat.
- **Zone de notification.** Les applis envoient leurs icônes à la fenêtre nommée `Shell_TrayWnd`. Ferrisdesk en crée une devant celle de l'Explorateur, lit chaque message, puis le transmet : l'Explorateur garde ses icônes.
- **Après un plantage.** Un deuxième `ferrisdesk.exe`, sans fenêtre, attend en arrière-plan. Si le premier s'arrête, il ramène la barre des tâches et les fichiers.

| Fichier | Rôle |
|---|---|
| `main.rs`, `capture.rs`, `stash.rs` | rabat, capture en direct, fichiers de la réserve |
| `enclos.rs`, `enclos/onglets.rs`, `titre.rs`, `devant.rs` | enclos |
| `dock.rs`, `clavier.rs`, `trayhost.rs`, `panneau.rs`, `pile.rs`, `ouvrir_avec.rs` | dock, zone de notification, ses panneaux et ses dossiers |
| `lanceur.rs`, `calcul.rs`, `applis.rs`, `recherche.rs`, `demarrer.rs`, `demarrer_epingler.rs` | vue des applis, menu Démarrer de Windows |
| `ilot.rs`, `notifs.rs`, `action_notif.rs`, `bulles.rs`, `copies.rs`, `temoin.rs` | îlot, notifications, volume, témoin du micro et de la caméra, historique du presse-papiers |
| `widgets.rs`, `agenda.rs` | widgets, agenda |
| `traits.rs` | les icônes de l'îlot |
| `sysinfo.rs`, `capteurs.rs`, `perf.rs` | mesures du PC et météo |
| `logiciels.rs`, `update.rs` | mises à jour des applis et de Ferrisdesk |
| `reglages.rs`, `config.rs`, `raccourcis.rs`, `sauvegarde.rs` | réglages, raccourcis clavier, sauvegarde |
| `gardien.rs` | remet Windows comme avant |
| `render.rs` | dessin : formes, images, texte |

</details>

## Soutenir

Ferrisdesk est fait par une seule personne. Si tu l'aimes, tu peux [m'offrir un café ☕](https://buymeacoffee.com/ferrisdesk). Merci !

## Licence

Gratuit pour un usage personnel et non commercial. Tu peux lire le code et le compiler pour toi, mais pas vendre ni
redistribuer Ferrisdesk, ni réutiliser son code, sans permission. Tous les autres droits sont réservés : voir [LICENSE](LICENSE).

*Ferris* est la mascotte non officielle de la communauté Rust. Ferrisdesk est un projet personnel, sans lien avec le
projet Rust ni la Rust Foundation.
