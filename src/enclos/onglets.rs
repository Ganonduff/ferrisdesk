//! Les onglets d'un enclos : plusieurs contenus dans un même cadre, chacun avec son nom, son
//! dossier et sa règle de tri. Une option de chaque enclos (clic droit → Onglets).
//!
//! Un enclos sans onglets n'a qu'un contenu, décrit par ses propres champs. Avec des onglets, ces
//! champs suivent le premier : une version de Ferrisdesk qui ne les connaît pas le montre encore.

use super::*;

/// Au-delà, ils ne se liraient plus.
const MAX: usize = 8;
/// En glissant un fichier : temps passé sur un onglet avant qu'il s'ouvre.
const OUVRIR_MS: u128 = 450;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Onglet {
    pub id: u64,
    pub nom: String,
    /// `None` : son propre dossier. Sinon : vue d'un dossier existant.
    pub dossier: Option<PathBuf>,
    pub regle: Regle,
}

impl Default for Onglet {
    fn default() -> Self {
        Self { id: 0, nom: String::new(), dossier: None, regle: Regle::Aucune }
    }
}

impl Onglet {
    /// Dossier dont il montre le contenu.
    pub(super) fn dir(&self) -> PathBuf {
        match &self.dossier {
            Some(d) => d.clone(),
            None => {
                let d = stash::app_dir().join("Enclos").join(self.id.to_string());
                let _ = std::fs::create_dir_all(&d);
                d
            }
        }
    }

    pub fn is_group(&self) -> bool {
        self.dossier.is_none()
    }
}

impl EnclosData {
    /// Ses contenus : ses onglets, ou l'unique contenu d'un enclos qui n'en a pas.
    pub fn contenus(&self) -> Vec<Onglet> {
        if self.onglets.is_empty() {
            vec![Onglet { id: self.id, nom: self.nom.clone(), dossier: self.dossier.clone(), regle: self.regle }]
        } else {
            self.onglets.clone()
        }
    }

    /// Le contenu affiché.
    pub(super) fn vue(&self) -> Onglet {
        let mut l = self.contenus();
        l.swap_remove(self.actif.min(l.len() - 1))
    }

    /// Change le contenu affiché (dossier, règle de tri).
    pub(super) fn changer_vue(&mut self, f: impl FnOnce(&mut Onglet)) {
        let mut v = self.vue();
        f(&mut v);
        if self.onglets.is_empty() {
            (self.dossier, self.regle) = (v.dossier, v.regle);
        } else {
            let n = self.actif.min(self.onglets.len() - 1);
            self.onglets[n] = v;
            self.aligner();
        }
    }

    fn aligner(&mut self) {
        self.actif = self.actif.min(self.onglets.len().saturating_sub(1));
        if let Some(o) = self.onglets.first() {
            (self.id, self.nom, self.dossier, self.regle) = (o.id, o.nom.clone(), o.dossier.clone(), o.regle);
        }
    }

    fn deplacer(&mut self, n: usize, vers: usize) {
        if n < self.onglets.len() && vers < self.onglets.len() {
            let o = self.onglets.remove(n);
            self.onglets.insert(vers, o);
            self.actif = vers;
            self.aligner();
        }
    }
}

/// Un numéro qu'aucun enclos ni onglet n'utilise.
pub(super) fn nouvel_id(st: &State) -> u64 {
    st.enclos.iter().flat_map(|f| f.data.contenus()).map(|o| o.id).max().unwrap_or(0) + 1
}

/// Ce qu'un enclos retient pour ses onglets, le temps qu'il est ouvert.
#[derive(Default)]
pub(super) struct Bande {
    /// Place de chaque onglet, au dernier dessin.
    rects: Vec<(f32, f32, f32, f32)>,
    pub(super) survol: Option<usize>,
    /// Le contenu arrive de la droite (1) ou de la gauche (-1), jusqu'à sa place (0).
    pub(super) glisse: f32,
    /// Onglet survolé avec un fichier, et depuis quand.
    attente: Option<(usize, std::time::Instant)>,
    /// Celui qu'on renomme.
    pub(super) renomme: Option<u64>,
    /// Ce que montraient les autres onglets : y revenir est immédiat.
    caches: HashMap<u64, (Vec<PathBuf>, Vec<stash::Item>)>,
}

/// Partage `place` entre des onglets qui voudraient ces largeurs : les plus longs cèdent d'abord.
fn largeurs(voulues: &[f32], place: f32) -> Vec<f32> {
    let mut max = f32::MAX;
    let mut tri = voulues.to_vec();
    tri.sort_by(f32::total_cmp);
    let mut reste = place;
    for (i, w) in tri.iter().enumerate() {
        let part = reste / (tri.len() - i) as f32;
        if *w > part {
            max = part.max(1.0);
            break;
        }
        reste -= w;
    }
    voulues.iter().map(|w| w.min(max)).collect()
}

/// De `a` (0) à `b` (1).
fn meler(a: u32, b: u32, t: f32) -> u32 {
    let voie = |d: u32| {
        let (x, y) = ((a >> d & 255) as f32, (b >> d & 255) as f32);
        ((x + (y - x) * t).round() as u32) << d
    };
    voie(0) | voie(8) | voie(16) | voie(24)
}

impl Enclos {
    /// Le « + » de la barre de titre, à côté du cadenas. Pas sur un enclos trop étroit.
    pub(super) fn bouton_plus(&self) -> Option<(f32, f32, f32, f32)> {
        let (s, w) = (self.scale, self.canvas.w as f32);
        let (_, cadenas) = title_buttons(w, self.data.barre(s), s);
        let c = cadenas.filter(|_| w > 190.0 * s && self.data.onglets.len() < MAX)?;
        Some((c.0 - c.2 - 2.0 * s, c.1, c.2, c.3))
    }

    pub(super) fn onglet_a(&self, x: i32, y: i32) -> Option<usize> {
        self.bande.rects.iter().position(|r| in_rect(*r, x, y))
    }

    /// Ce qu'il y a derrière la barre de titre : le volet actif le laisse voir, et ne fait ainsi
    /// qu'un avec le contenu. À prendre avant de dessiner la barre.
    pub(super) fn fond_du_volet(&self, base: f32) -> Vec<u32> {
        if self.data.onglets.is_empty() {
            return Vec::new();
        }
        let n = (base.ceil() as i32).min(self.canvas.h) * self.canvas.w;
        self.canvas.px[..n as usize].to_vec()
    }

    /// Les onglets, en volets dans la barre de titre (de hauteur `base`).
    pub(super) fn draw_onglets(&mut self, text: &mut Text, base: f32, fg: [u8; 3], dessous: &[u32]) {
        self.bande.rects.clear();
        let total = self.data.onglets.len();
        if total == 0 {
            return;
        }
        let (s, wf) = (self.scale, self.canvas.w as f32);
        let (px, clair) = (12.5 * s, fg[0] > 128);
        let clip = |_: i32, _: i32| true;
        let (roll, cadenas) = title_buttons(wf, base, s);
        let droite = self.bouton_plus().or(cadenas).unwrap_or(roll).0;
        // Un peu de barre reste libre au bout, pour attraper l'enclos.
        let (bord, y) = (10.0 * s, (5.0 * s).min(base * 0.2));
        let place = (droite - 26.0 * s - bord).max(20.0 * s);
        let voulues: Vec<f32> = self.data.onglets.iter().map(|o| (text.measure(&o.nom, px) + 28.0 * s).clamp(52.0 * s, 170.0 * s)).collect();
        let (h, trait_) = (base - y, if clair { [255, 255, 255] } else { [0, 0, 0] });
        let actif = self.data.actif.min(total - 1);
        let survol = self.bande.survol;
        let mut x = bord;
        for (n, w) in largeurs(&voulues, place).into_iter().enumerate() {
            let vu = survol == Some(n);
            if n == actif {
                self.volet(dessous, (x, y, w, h), 8.0 * s);
            } else if vu {
                self.canvas.fill_round_rect(x + 2.0 * s, y + 2.0 * s, w - 4.0 * s, h - 6.0 * s, 6.0 * s, trait_, 0.10);
            }
            // Un trait entre deux onglets au repos.
            let calme = |i: usize| i != actif && survol != Some(i);
            if n + 1 < total && calme(n) && calme(n + 1) {
                self.canvas.fill_round_rect(x + w - 0.5 * s, y + h * 0.28, 1.0 * s, h * 0.44, 0.0, fg, 0.28);
            }
            let nom = crate::ilot::fit(text, &self.data.onglets[n].nom, px, w - (16.0 * s).min(w * 0.2));
            let tw = text.measure(&nom, px);
            let (tx, ty) = (x + (w - tw) / 2.0, y + (h - 2.0 * s) / 2.0 - px * 0.68);
            if clair {
                text.draw(&mut self.canvas, tx + 1.0, ty + 1.0, &nom, px, [0, 0, 0], 0.4, &clip);
            }
            text.draw(&mut self.canvas, tx, ty, &nom, px, fg, if n == actif { 1.0 } else if vu { 0.9 } else { 0.68 }, &clip);
            self.bande.rects.push((x, y, w, h));
            x += w;
        }
    }

    /// Le volet actif : coins ronds en haut, évasé en bas, percé dans la barre de titre.
    fn volet(&mut self, dessous: &[u32], (x, y, w, h): (f32, f32, f32, f32), r: f32) {
        let r = r.min(h / 2.0).min(w / 2.0);
        let (lw, bas) = (self.canvas.w, y + h);
        for py in y.floor() as i32..(bas.ceil() as i32).min(dessous.len() as i32 / lw) {
            for px in ((x - r).floor() as i32).max(0)..((x + w + r).ceil() as i32).min(lw) {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                // Distance au bord le plus proche, à gauche ou à droite (négative : dehors).
                let d = (cx - x).min(x + w - cx);
                let couvre = if d < 0.0 {
                    let (dx, dy) = (r + d, cy - (bas - r));
                    if dy > 0.0 { ((dx * dx + dy * dy).sqrt() - r + 0.5).clamp(0.0, 1.0) } else { 0.0 }
                } else {
                    let (dx, dy) = ((r - d).max(0.0), (r - (cy - y)).max(0.0));
                    let coin = if dx > 0.0 && dy > 0.0 { r - (dx * dx + dy * dy).sqrt() } else { (cy - y).min(d + r) };
                    (coin + 0.5).clamp(0.0, 1.0)
                };
                if couvre > 0.0 {
                    let i = (py * lw + px) as usize;
                    self.canvas.px[i] = meler(self.canvas.px[i], dessous[i], couvre);
                    self.canvas.blend_premul(px, py, 0xFFFF_FFFF, 0.10 * couvre);
                }
            }
        }
    }

    /// Passe à cet onglet. Faux s'il est déjà affiché.
    fn passer_a(&mut self, n: usize) -> bool {
        if n >= self.data.onglets.len() || n == self.data.actif {
            return false;
        }
        let avant = self.data.vue().id;
        self.bande.caches.insert(avant, (std::mem::take(&mut self.listing), std::mem::take(&mut self.items)));
        self.bande.glisse = if n > self.data.actif { 1.0 } else { -1.0 };
        self.data.actif = n;
        self.afficher();
        true
    }

    /// Montre l'onglet actif depuis le début, avec ce qu'on savait déjà de lui.
    fn afficher(&mut self) {
        (self.listing, self.items) = self.bande.caches.remove(&self.data.vue().id).unwrap_or_default();
        (self.scroll, self.scroll_target, self.hover, self.press) = (0.0, 0.0, None, None);
    }
}

/// Redessine tout de suite, et relance l'animation.
fn montrer(hwnd: HWND) {
    refresh(hwnd);
    save();
    unsafe {
        SetTimer(hwnd, ANIM_TIMER, 8, None);
        let _ = InvalidateRect(hwnd, None, false);
        let _ = UpdateWindow(hwnd);
    }
}

pub(super) fn choisir(hwnd: HWND, n: usize) {
    finish_rename(hwnd, true); // un nom en cours de saisie est gardé
    if with_enclos(hwnd, |f, _| f.passer_a(n)) == Some(true) {
        montrer(hwnd);
    }
}

/// La molette sur la bande : l'onglet d'à côté.
pub(super) fn voisin(hwnd: HWND, avant: bool) {
    let n = with_enclos(hwnd, |f, _| if avant { f.data.actif.checked_sub(1) } else { Some(f.data.actif + 1) }).flatten();
    if let Some(n) = n {
        choisir(hwnd, n);
    }
}

/// Un fichier survole l'enclos : l'onglet sous la souris s'ouvre au bout d'un instant.
pub(super) fn survoler(hwnd: HWND, p: Option<(i32, i32)>) -> Option<windows::Win32::System::Ole::DROPEFFECT> {
    let r = with_enclos(hwnd, |f, _| {
        let ici = p.and_then(|p| f.onglet_a(p.0, p.1));
        let change = std::mem::replace(&mut f.bande.survol, ici) != ici;
        let Some(n) = ici else {
            f.bande.attente = None;
            return (change, None);
        };
        match f.bande.attente {
            Some((m, t)) if m == n => (change, (n != f.data.actif && t.elapsed().as_millis() > OUVRIR_MS).then_some(n)),
            _ => {
                f.bande.attente = Some((n, std::time::Instant::now()));
                (change, None)
            }
        }
    });
    if let Some((change, ouvrir)) = r {
        if let Some(n) = ouvrir {
            choisir(hwnd, n);
        } else if change {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }
    None
}

/// Le dossier où vont des fichiers lâchés à cet endroit.
pub(super) fn dossier_a(hwnd: HWND, p: POINT) -> Option<PathBuf> {
    with_enclos(hwnd, |f, _| match f.onglet_a(p.x, p.y) {
        Some(n) => f.data.onglets[n].dir(),
        None => f.data.dir(),
    })
}

/// Option « Onglets » cochée : le contenu de l'enclos devient le premier.
pub(super) fn activer(hwnd: HWND) {
    with_enclos(hwnd, |f, _| {
        let mut o = f.data.vue();
        if o.nom.trim().is_empty() {
            o.nom = sans_nom();
        }
        (f.data.onglets, f.data.actif, f.title_t) = (vec![o], 0, 1.0);
        f.data.aligner();
    });
    montrer(hwnd);
}

/// Nom du premier onglet d'un enclos qui n'en avait pas.
fn sans_nom() -> String {
    format!("{} 1", tr("Onglet", "Tab"))
}

fn demander(hwnd: HWND, question: &str) -> bool {
    let (m, t) = (wide(question), wide("Ferrisdesk"));
    unsafe { MessageBoxW(hwnd, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// Sort les fichiers de ces contenus (jamais ceux d'un dossier existant, qui n'est que montré).
/// Faux si Windows n'a pas tout déplacé : il ne faut alors rien supprimer.
pub(super) fn vider(hwnd: HWND, l: &[Onglet], vers: &Path) -> bool {
    for o in l.iter().filter(|o| o.is_group()) {
        let dir = o.dir();
        let files = stash::list_dir(&dir);
        if !files.is_empty() && !stash::move_to(hwnd, &files, vers) {
            return false;
        }
        let _ = std::fs::remove_dir(&dir);
    }
    true
}

pub(super) fn nombre_de_fichiers(l: &[Onglet]) -> usize {
    l.iter().filter(|o| o.is_group()).map(|o| stash::list_dir(&o.dir()).len()).sum()
}

/// Option décochée : l'enclos ne garde que son premier onglet, avec les fichiers des autres.
pub(super) fn desactiver(hwnd: HWND) {
    let Some(l) = with_enclos(hwnd, |f, _| f.data.onglets.clone()) else { return };
    let Some((premier, autres)) = l.split_first() else { return };
    let vers = if premier.is_group() { premier.dir() } else { stash::desktop_dir() };
    if !autres.is_empty() {
        let ou = if premier.is_group() {
            format!("{} « {} ».", tr("Leurs fichiers vont dans", "Their files go to"), premier.nom)
        } else {
            tr("Leurs fichiers retournent sur le bureau.", "Their files go back to the desktop.").to_string()
        };
        let q = format!("{} « {} » ?\n\n{ou}", tr("Retirer les onglets et ne garder que", "Remove the tabs and keep only"), premier.nom);
        if !demander(hwnd, &q) || !vider(hwnd, autres, &vers) {
            refresh_all();
            return;
        }
    }
    with_enclos(hwnd, |f, _| {
        f.data.actif = 0;
        f.data.aligner();
        f.data.onglets.clear();
        if f.data.nom == sans_nom() {
            f.data.nom.clear();
        }
        f.bande = Bande::default();
        f.afficher();
    });
    montrer(hwnd);
}

fn ajouter(hwnd: HWND, dossier: Option<PathBuf>) {
    if with_enclos(hwnd, |f, _| f.data.onglets.is_empty()) == Some(true) {
        activer(hwnd);
    }
    let Some(id) = with(|st| nouvel_id(st)) else { return };
    let nomme = dossier.is_some();
    let ajoute = with_enclos(hwnd, |f, _| {
        let n = f.data.onglets.len();
        if n >= MAX {
            return false;
        }
        let nom = match &dossier {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()),
            None => format!("{} {}", tr("Onglet", "Tab"), n + 1),
        };
        f.data.onglets.push(Onglet { id, nom, dossier, regle: Regle::Aucune });
        f.passer_a(n)
    });
    if ajoute == Some(true) {
        montrer(hwnd);
        if !nomme {
            renommer(hwnd, usize::MAX);
        }
    }
}

/// Le « + » : un onglet vide, ou qui montre un dossier.
pub(super) fn menu_plus(hwnd: HWND) {
    let e = [Entry::Item(5, tr("Nouvel onglet", "New tab"), false), Entry::Item(6, tr("Nouvel onglet dossier…", "New folder tab…"), false)];
    commande_ajout(hwnd, show_menu(hwnd, &e));
}

fn commande_ajout(hwnd: HWND, cmd: u32) {
    match cmd {
        5 => ajouter(hwnd, None),
        6 => {
            if let Some(p) = stash::pick_folder(hwnd, tr("Dossier à afficher dans l'onglet", "Folder to show in the tab")) {
                ajouter(hwnd, Some(p));
            }
        }
        _ => {}
    }
}

/// Ouvre la saisie du nom sur l'onglet (`usize::MAX` : l'onglet actif).
pub(super) fn renommer(hwnd: HWND, n: usize) {
    let place = with_enclos(hwnd, |f, _| {
        let n = if n == usize::MAX { f.data.actif } else { n };
        let (o, r) = (f.data.onglets.get(n)?, *f.bande.rects.get(n)?);
        f.bande.renomme = Some(o.id);
        Some((o.nom.clone(), r, f.scale, f.canvas.w as f32))
    });
    let Some((nom, r, s, w)) = place.flatten() else { return };
    // Assez large pour écrire, sans sortir de l'enclos.
    let l = r.2.max(110.0 * s).min(w - 12.0 * s);
    let x = r.0.min(w - l - 6.0 * s).max(6.0 * s);
    let cadre = RECT { left: x as i32, top: (r.1 + 2.0 * s) as i32, right: (x + l) as i32, bottom: (r.1 + r.3 - 4.0 * s) as i32 };
    ouvrir_saisie(hwnd, &wide(&nom), cadre, s, -1, &Style::default());
}

/// Fin de la saisie. (Un onglet sans nom ne se verrait plus : un nom vide est ignoré.)
pub(super) fn nommer(hwnd: HWND, id: u64, nom: &str) {
    if !nom.is_empty() {
        with_enclos(hwnd, |f, _| f.data.onglets.iter_mut().filter(|o| o.id == id).for_each(|o| o.nom = nom.to_string()));
        with_enclos(hwnd, |f, _| f.data.aligner());
        save();
    }
}

fn supprimer(hwnd: HWND, n: usize) {
    let Some(o) = with_enclos(hwnd, |f, _| f.data.onglets.get(n).cloned()).flatten() else { return };
    let seul = std::slice::from_ref(&o);
    let suite = if !o.is_group() {
        tr("Le dossier lui-même n'est pas touché.", "The folder itself is not touched.")
    } else if nombre_de_fichiers(seul) > 0 {
        tr("Ses fichiers retournent sur le bureau.", "Its files go back to the desktop.")
    } else {
        ""
    };
    let q = format!("{} « {} » ?\n\n{suite}", tr("Supprimer l'onglet", "Delete the tab"), o.nom);
    if !demander(hwnd, q.trim_end()) || !vider(hwnd, seul, &stash::desktop_dir()) {
        refresh_all();
        return;
    }
    with_enclos(hwnd, |f, _| {
        f.data.onglets.retain(|x| x.id != o.id);
        f.data.aligner();
        f.afficher();
    });
    montrer(hwnd);
}

/// Clic droit sur un onglet.
pub(super) fn menu_onglet(hwnd: HWND, n: usize) {
    choisir(hwnd, n);
    let Some((o, total)) = with_enclos(hwnd, |f, _| (f.data.vue(), f.data.onglets.len())) else { return };
    let mut e = vec![Entry::Item(1, tr("Renommer l'onglet", "Rename the tab"), false)];
    if n > 0 {
        e.push(Entry::Item(2, tr("Déplacer à gauche", "Move left"), false));
    }
    if n + 1 < total {
        e.push(Entry::Item(3, tr("Déplacer à droite", "Move right"), false));
    }
    e.push(Entry::Item(4, tr("Ouvrir dans l'Explorateur", "Open in File Explorer"), false));
    if total < MAX {
        e.push(Entry::Sep);
        e.push(Entry::Item(5, tr("Nouvel onglet", "New tab"), false));
        e.push(Entry::Item(6, tr("Nouvel onglet dossier…", "New folder tab…"), false));
    }
    e.push(Entry::Sep);
    if total > 1 {
        e.push(Entry::Item(7, tr("Supprimer l'onglet", "Delete the tab"), false));
    }
    e.push(Entry::Item(8, tr("Options de l'enclos…", "Pen options…"), false));
    match show_menu(hwnd, &e) {
        1 => renommer(hwnd, n),
        c @ (2 | 3) => {
            with_enclos(hwnd, |f, _| f.data.deplacer(n, if c == 2 { n - 1 } else { n + 1 }));
            montrer(hwnd);
        }
        4 => stash::open(&o.dir()),
        7 => supprimer(hwnd, n),
        8 => enclos_menu(hwnd),
        c => commande_ajout(hwnd, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn onglet(id: u64, nom: &str) -> Onglet {
        Onglet { id, nom: nom.into(), ..Default::default() }
    }

    #[test]
    fn donnees() {
        // Un enclos d'avant les onglets se lit tel quel, et n'a qu'un contenu : le sien.
        let mut d: EnclosData = serde_json::from_str(r#"{"id":4,"nom":"Jeux","dossier":null,"regle":"images"}"#).unwrap();
        assert!(d.onglets.is_empty());
        let v = d.vue();
        assert_eq!((v.id, v.nom.as_str(), v.regle, d.contenus().len()), (4, "Jeux", Regle::Images, 1));
        d.changer_vue(|v| v.regle = Regle::Musique);
        assert_eq!(d.regle, Regle::Musique);
        // Avec des onglets, ses champs suivent le premier.
        (d.onglets, d.actif) = (vec![onglet(4, "A"), onglet(7, "B"), onglet(9, "C")], 1);
        d.changer_vue(|v| v.dossier = Some("D:\\x".into()));
        assert_eq!((d.id, d.is_group(), d.dossier.is_none()), (4, false, true));
        d.deplacer(1, 0);
        assert_eq!((d.id, d.actif, d.dossier.is_some()), (7, 0, true));
        // Le dernier disparaît alors qu'il était affiché ; et un fichier abîmé ne plante pas.
        d.actif = 2;
        d.onglets.pop();
        d.aligner();
        assert_eq!((d.actif, d.vue().nom.as_str()), (1, "A"));
        d.actif = 50;
        assert_eq!(d.vue().nom, "A");
        let relu: EnclosData = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(relu.contenus().iter().map(|o| o.id).collect::<Vec<_>>(), [7, 4]);
    }

    #[test]
    fn partage_de_la_place() {
        assert_eq!(largeurs(&[50.0, 80.0], 300.0), [50.0, 80.0]);
        assert_eq!(largeurs(&[40.0, 160.0, 160.0], 240.0), [40.0, 100.0, 100.0]);
        let l = largeurs(&[60.0; 8], 300.0);
        assert!((l.iter().sum::<f32>() - 300.0).abs() < 0.1);
    }

    /// Passer d'un onglet à l'autre, cliquer dans la bande, puis les dessins :
    /// `FERRISDESK_RENDU=dossier cargo test rendu_onglets -- --ignored` (LOCALAPPDATA d'essai)
    #[test]
    #[ignore]
    fn rendu_onglets() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let mut t = Text::new();
        let fichiers = || [r"C:\Windows", r"C:\Windows\notepad.exe", r"C:\Windows\win.ini"].iter().map(|p| stash::load_item(p.into())).collect::<Vec<_>>();
        // Sans onglets : le « + » à côté du cadenas, et le titre qui lui laisse la place.
        let mut e = unsafe { super::super::tests::essai(Style::default(), false, (380, 230), HWND::default()) };
        (e.items, e.title_t, e.btn_hover) = (fichiers(), 1.0, 3);
        e.paint(&mut t);
        crate::render::enregistrer(&e.canvas, "onglets_aucun");
        let p = e.bouton_plus().unwrap();
        assert_eq!(button_at(&e, (p.0 + p.2 / 2.0) as i32, (p.1 + p.3 / 2.0) as i32), 3);
        for (nom, masque, w, teinte, n) in [("onglets", false, 380, Couleur::Noir, 3), ("onglets_sans_titre", true, 380, Couleur::Noir, 3), ("onglets_clair", false, 380, Couleur::Clair, 3), ("onglets_serres", false, 260, Couleur::Noir, 6), ("onglets_max", false, 420, Couleur::Noir, 8)] {
            let mut e = unsafe { super::super::tests::essai(Style { masque: Some(masque), survol: Some(true), ..Default::default() }, false, (w, 230), HWND::default()) };
            e.data.teinte = teinte;
            e.data.onglets = ["Travail", "Jeux", "Photos de vacances", "Musique", "Divers", "Archives"].iter().cycle().take(n).enumerate().map(|(i, n)| onglet(i as u64 + 1, n)).collect();
            e.items = fichiers();
            (e.title_t, e.hover_in) = (1.0, true);
            e.bande.survol = Some(1);
            e.paint(&mut t);
            crate::render::enregistrer(&e.canvas, nom);
            assert_eq!((e.bande.rects.len(), e.bouton_plus().is_some()), (n, n < MAX));
            let der = *e.bande.rects.last().unwrap();
            let bout = title_buttons(w as f32, e.data.barre(e.scale), e.scale).1.unwrap().0;
            assert!(der.0 + der.2 + 20.0 <= e.bouton_plus().map_or(bout, |p| p.0), "{nom} : {der:?}, plus de quoi attraper l'enclos");
            assert!(e.title_wanted(), "la barre porte les onglets : elle reste");
            // Chaque onglet se trouve là où il est dessiné ; les icônes commencent dessous.
            let c = |r: (f32, f32, f32, f32)| ((r.0 + r.2 / 2.0) as i32, (r.1 + r.3 / 2.0) as i32);
            let p = c(e.bande.rects[1]);
            assert_eq!((e.onglet_a(p.0, p.1), e.item_at(p.0, p.1)), (Some(1), None));
            assert!(e.cells().0[0].1 >= der.1 + der.3);
            assert!(e.passer_a(1) && !e.passer_a(1) && e.items.is_empty());
            assert_eq!(e.bande.glisse, 1.0);
            e.bande.glisse = 0.4;
            e.items = fichiers();
            e.items.truncate(1);
            e.paint(&mut t);
            crate::render::enregistrer(&e.canvas, &format!("{nom}_2"));
            // Retour au premier : ses éléments sont encore là, sans relire le dossier.
            assert!(e.passer_a(0) && e.items.len() == 3);
        }
    }

    /// De vrais dossiers, dans un dossier d'essai : ranger dans un onglet, puis les retirer.
    /// `cargo test onglets_reels -- --ignored` (LOCALAPPDATA d'essai ; rien n'est affiché.)
    #[test]
    #[ignore]
    fn onglets_reels() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        classe();
        ST.with(|s| *s.borrow_mut() = Some(State { enclos: Vec::new(), text: Text::new(), hidden: true, main: HWND::default(), seen: HashSet::new() }));
        create_at(None, Some([100, 100, 380, 260]), &[]);
        let h = hwnds()[0];
        ajouter(h, Some(r"C:\Windows\Web".into()));
        ajouter(h, None);
        finish_rename(h, false);
        let l = with_enclos(h, |f, _| (f.data.onglets.clone(), f.data.actif)).unwrap();
        assert_eq!((l.0.len(), l.1, l.0[1].nom.as_str()), (3, 2, "Web"));
        let ids: HashSet<u64> = l.0.iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), 3);
        // Un nouvel enclos ne reprend jamais le dossier d'un onglet.
        assert_eq!(with(|st| nouvel_id(st)), Some(l.0[2].id + 1));
        assert_eq!(groupes().len(), 2, "le dossier existant n'est pas à nous");
        // Un fichier dans chacun des deux onglets « groupe ».
        for (n, o) in [(0, &l.0[0]), (2, &l.0[2])] {
            std::fs::write(o.dir().join(format!("essai{n}.txt")), "x").unwrap();
        }
        let vus = || with_enclos(h, |f, _| f.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>()).unwrap();
        refresh_all();
        assert_eq!(vus(), ["essai2.txt"]);
        choisir(h, 1);
        assert!(!vus().is_empty() && vus() != ["essai2.txt"]);
        voisin(h, true);
        assert_eq!(vus(), ["essai0.txt"]);
        voisin(h, true);
        assert_eq!(vus(), ["essai0.txt"], "déjà au premier");
        // Fermé puis rouvert : tout revient.
        let relu = load_all();
        assert_eq!((relu.len(), relu[0].onglets.len(), relu[0].actif), (1, 3, 0));
        // Tout regrouper dans le premier : le dossier existant n'est pas touché.
        let avant = stash::list_dir(Path::new(r"C:\Windows\Web")).len();
        assert_eq!(nombre_de_fichiers(&l.0), 2);
        assert!(vider(h, &l.0[1..], &l.0[0].dir()));
        assert_eq!(stash::list_dir(&l.0[0].dir()).len(), 2);
        assert_eq!(stash::list_dir(Path::new(r"C:\Windows\Web")).len(), avant);
        let _ = std::fs::remove_dir_all(l.0[0].dir());
        unsafe {
            glisser::refuser(h);
            let _ = DestroyWindow(h);
        }
        let _ = std::fs::remove_file(store_path());
    }
}
