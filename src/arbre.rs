//! Le partage de l'écran du mode Mosaïque, sans aucune fenêtre : seulement des rectangles.
//!
//! Chaque écran est coupé en deux, puis chaque moitié peut l'être encore. Une nouvelle fenêtre
//! prend la moitié de la place de celle qui est active ; quand une fenêtre part, sa voisine
//! récupère la place.

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Zone {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Zone {
    pub fn contient(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Entre `self` (0) et `b` (1), ou un peu au-delà.
    pub fn vers(&self, b: &Zone, p: f32) -> Zone {
        let e = |a: f32, b: f32| a + (b - a) * p;
        Zone { x: e(self.x, b.x), y: e(self.y, b.y), w: e(self.w, b.w).max(1.0), h: e(self.h, b.h).max(1.0) }
    }

    /// La même, réduite autour de son centre.
    pub fn reduite(&self, f: f32) -> Zone {
        let (cx, cy) = self.centre();
        Zone { x: cx - self.w * f / 2.0, y: cy - self.h * f / 2.0, w: self.w * f, h: self.h * f }
    }

    /// Le bord le plus proche de ce point, en proportion.
    pub fn bord_proche(&self, x: f32, y: f32) -> Dir {
        let (dx, dy) = ((x - self.x) / self.w - 0.5, (y - self.y) / self.h - 0.5);
        match (dx.abs() > dy.abs(), dx > 0.0, dy > 0.0) {
            (true, false, _) => Dir::Gauche,
            (true, true, _) => Dir::Droite,
            (false, _, false) => Dir::Haut,
            (false, _, true) => Dir::Bas,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Gauche,
    Droite,
    Haut,
    Bas,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sens {
    CoteACote,
    LUneSurLAutre,
}

#[derive(Clone, PartialEq, Debug)]
enum Noeud {
    Fenetre(isize),
    Coupe(Box<Coupe>),
}

#[derive(Clone, PartialEq, Debug)]
struct Coupe {
    sens: Sens,
    /// La part de la première moitié.
    part: f32,
    a: Noeud,
    b: Noeud,
}

const PART: (f32, f32) = (0.12, 0.88);

impl Coupe {
    fn zones(&self, z: Zone, ecart: f32) -> (Zone, Zone) {
        match self.sens {
            Sens::CoteACote => {
                let w = ((z.w - ecart) * self.part).max(1.0);
                (Zone { w, ..z }, Zone { x: z.x + w + ecart, w: (z.w - ecart - w).max(1.0), ..z })
            }
            Sens::LUneSurLAutre => {
                let h = ((z.h - ecart) * self.part).max(1.0);
                (Zone { h, ..z }, Zone { y: z.y + h + ecart, h: (z.h - ecart - h).max(1.0), ..z })
            }
        }
    }
}

impl Noeud {
    fn placer(&self, z: Zone, ecart: f32, out: &mut Vec<(isize, Zone)>) {
        match self {
            Noeud::Fenetre(h) => out.push((*h, z)),
            Noeud::Coupe(c) => {
                let (za, zb) = c.zones(z, ecart);
                c.a.placer(za, ecart, out);
                c.b.placer(zb, ecart, out);
            }
        }
    }

    fn trouver(&mut self, h: isize) -> Option<&mut Noeud> {
        match self {
            Noeud::Fenetre(x) => (*x == h).then_some(self),
            Noeud::Coupe(c) => {
                let Coupe { a, b, .. } = &mut **c;
                a.trouver(h).or_else(|| b.trouver(h))
            }
        }
    }

    fn contient(&self, h: isize) -> bool {
        match self {
            Noeud::Fenetre(x) => *x == h,
            Noeud::Coupe(c) => c.a.contient(h) || c.b.contient(h),
        }
    }

    fn sans(self, h: isize) -> Option<Noeud> {
        match self {
            Noeud::Fenetre(x) => (x != h).then_some(self),
            Noeud::Coupe(c) => {
                let Coupe { sens, part, a, b } = *c;
                match (a.sans(h), b.sans(h)) {
                    (Some(a), Some(b)) => Some(Noeud::Coupe(Box::new(Coupe { sens, part, a, b }))),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    fn etirer(&mut self, z: Zone, ecart: f32, h: isize, bord: Dir, v: f32) -> bool {
        let Noeud::Coupe(c) = self else { return false };
        let (za, zb) = c.zones(z, ecart);
        let dans_a = c.a.contient(h);
        // La coupe la plus proche de la fenêtre d'abord.
        if if dans_a { c.a.etirer(za, ecart, h, bord, v) } else { c.b.etirer(zb, ecart, h, bord, v) } {
            return true;
        }
        let part = match (c.sens, bord, dans_a) {
            (Sens::CoteACote, Dir::Droite, true) => (v - z.x) / (z.w - ecart),
            (Sens::CoteACote, Dir::Gauche, false) => (v - ecart - z.x) / (z.w - ecart),
            (Sens::LUneSurLAutre, Dir::Bas, true) => (v - z.y) / (z.h - ecart),
            (Sens::LUneSurLAutre, Dir::Haut, false) => (v - ecart - z.y) / (z.h - ecart),
            _ => return false,
        };
        c.part = part.clamp(PART.0, PART.1);
        true
    }

    fn tourner(&mut self, h: isize) -> bool {
        let Noeud::Coupe(c) = self else { return false };
        if c.a == Noeud::Fenetre(h) || c.b == Noeud::Fenetre(h) {
            c.sens = if c.sens == Sens::CoteACote { Sens::LUneSurLAutre } else { Sens::CoteACote };
            return true;
        }
        c.a.tourner(h) || c.b.tourner(h)
    }
}

/// Les fenêtres d'un écran.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Arbre(Option<Noeud>);

impl Arbre {
    pub fn vide(&self) -> bool {
        self.0.is_none()
    }

    pub fn contient(&self, h: isize) -> bool {
        self.0.as_ref().is_some_and(|n| n.contient(h))
    }

    /// La place de chaque fenêtre, avec cet écart entre elles.
    pub fn placer(&self, z: Zone, ecart: f32) -> Vec<(isize, Zone)> {
        let mut out = Vec::new();
        if let Some(n) = &self.0 {
            n.placer(z, ecart, &mut out);
        }
        out
    }

    /// Ajoute une fenêtre à côté de `cible` (à défaut, de la dernière) : de ce côté-là, ou dans
    /// le sens où il y a le plus de place.
    pub fn inserer(&mut self, h: isize, cible: Option<isize>, cote: Option<Dir>, z: Zone, ecart: f32) {
        if self.contient(h) {
            return;
        }
        let places = self.placer(z, ecart);
        let Some((cible, place)) = places.iter().find(|p| Some(p.0) == cible).or(places.last()).copied() else {
            self.0 = Some(Noeud::Fenetre(h));
            return;
        };
        let sens = match cote {
            Some(Dir::Gauche | Dir::Droite) => Sens::CoteACote,
            Some(Dir::Haut | Dir::Bas) => Sens::LUneSurLAutre,
            None if place.w >= place.h => Sens::CoteACote,
            None => Sens::LUneSurLAutre,
        };
        if let Some(n) = self.0.as_mut().and_then(|n| n.trouver(cible)) {
            let (a, b) = if matches!(cote, Some(Dir::Gauche | Dir::Haut)) { (h, cible) } else { (cible, h) };
            *n = Noeud::Coupe(Box::new(Coupe { sens, part: 0.5, a: Noeud::Fenetre(a), b: Noeud::Fenetre(b) }));
        }
    }

    pub fn retirer(&mut self, h: isize) {
        self.0 = self.0.take().and_then(|n| n.sans(h));
    }

    /// Met `b` à la place de `a`.
    pub fn remplacer(&mut self, a: isize, b: isize) {
        if let Some(n) = self.0.as_mut().and_then(|n| n.trouver(a)) {
            *n = Noeud::Fenetre(b);
        }
    }

    /// Le bord de cette fenêtre passe à `v` : la voisine s'ajuste. Faux si ce bord est celui de
    /// l'écran.
    pub fn etirer(&mut self, h: isize, bord: Dir, v: f32, z: Zone, ecart: f32) -> bool {
        self.contient(h) && self.0.as_mut().is_some_and(|n| n.etirer(z, ecart, h, bord, v))
    }

    /// Côte à côte, ou l'une sur l'autre.
    pub fn tourner(&mut self, h: isize) -> bool {
        self.0.as_mut().is_some_and(|n| n.tourner(h))
    }
}

/// La fenêtre la plus proche dans cette direction.
pub fn voisine(places: &[(isize, Zone)], h: isize, dir: Dir) -> Option<isize> {
    let z = places.iter().find(|p| p.0 == h)?.1;
    let (cx, cy) = z.centre();
    places
        .iter()
        .filter(|p| p.0 != h)
        .filter_map(|(i, v)| {
            let (vx, vy) = v.centre();
            // Ce qui sépare les bords, et de combien on s'écarte sur le côté.
            let (loin, cote) = match dir {
                Dir::Gauche => (z.x - (v.x + v.w), (v.y - cy).max(cy - v.y - v.h).max(0.0)),
                Dir::Droite => (v.x - (z.x + z.w), (v.y - cy).max(cy - v.y - v.h).max(0.0)),
                Dir::Haut => (z.y - (v.y + v.h), (v.x - cx).max(cx - v.x - v.w).max(0.0)),
                Dir::Bas => (v.y - (z.y + z.h), (v.x - cx).max(cx - v.x - v.w).max(0.0)),
            };
            let centres = (vx - cx).abs() + (vy - cy).abs();
            (loin > -2.0).then_some((loin + cote * 2.0 + centres * 0.01, *i))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|x| x.1)
}

/// Une courbe de Bézier comme en CSS : `x` est le temps, le résultat l'avancement.
pub fn courbe((x1, y1, x2, y2): (f32, f32, f32, f32), x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let b = |a: f32, c: f32, t: f32| 3.0 * (1.0 - t).powi(2) * t * a + 3.0 * (1.0 - t) * t * t * c + t.powi(3);
    let (mut bas, mut haut) = (0.0, 1.0);
    for _ in 0..18 {
        let m = (bas + haut) / 2.0;
        if b(x1, x2, m) < x {
            bas = m;
        } else {
            haut = m;
        }
    }
    b(y1, y2, (bas + haut) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const Z: Zone = Zone { x: 0.0, y: 0.0, w: 1610.0, h: 910.0 };
    const E: f32 = 10.0;

    fn arbre(n: isize) -> Arbre {
        let mut a = Arbre::default();
        (1..=n).for_each(|h| a.inserer(h, Some(h - 1), None, Z, E));
        a
    }

    fn place(a: &Arbre, h: isize) -> Zone {
        a.placer(Z, E).into_iter().find(|p| p.0 == h).unwrap().1
    }

    /// Rien ne se chevauche, rien ne dépasse, et l'écart est respecté.
    fn verifier(a: &Arbre) {
        let p = a.placer(Z, E);
        for (i, (_, z)) in p.iter().enumerate() {
            assert!(z.x >= -0.1 && z.y >= -0.1 && z.x + z.w <= Z.w + 0.1 && z.y + z.h <= Z.h + 0.1, "{z:?}");
            for (_, v) in &p[..i] {
                let separes = (z.x - v.x - v.w).max(v.x - z.x - z.w).max(z.y - v.y - v.h).max(v.y - z.y - z.h);
                assert!(separes >= E - 0.1, "{z:?} {v:?}");
            }
        }
    }

    #[test]
    fn partage() {
        let a = arbre(3);
        assert_eq!(place(&arbre(1), 1), Z);
        assert_eq!(place(&a, 1), Zone { w: 800.0, ..Z });
        assert_eq!(place(&a, 2), Zone { x: 810.0, y: 0.0, w: 800.0, h: 450.0 });
        assert_eq!(place(&a, 3), Zone { x: 810.0, y: 460.0, w: 800.0, h: 450.0 });
        // La 2 part : la 3 prend toute la moitié. La 1 aussi : elle a tout.
        let mut b = a.clone();
        b.retirer(2);
        assert_eq!(place(&b, 3), Zone { x: 810.0, y: 0.0, w: 800.0, h: 910.0 });
        b.retirer(1);
        assert_eq!(place(&b, 3), Z);
        b.retirer(3);
        assert!(b.vide() && b.placer(Z, E).is_empty());
        // Déposée à gauche de la 3.
        let mut b = a.clone();
        b.inserer(9, Some(3), Some(Dir::Gauche), Z, E);
        assert!(place(&b, 9).x < place(&b, 3).x && place(&b, 9).y == place(&b, 3).y);
        (0..12).for_each(|n| verifier(&arbre(n)));
        // Échangées.
        let mut b = a.clone();
        b.remplacer(1, 0);
        b.remplacer(3, 1);
        b.remplacer(0, 3);
        assert_eq!((place(&b, 1), place(&b, 3)), (place(&a, 3), place(&a, 1)));
        let mut b = a.clone();
        assert!(b.tourner(3) && !b.tourner(77));
        assert_eq!(place(&b, 3).y, 0.0);
        verifier(&b);
    }

    #[test]
    fn bords_a_la_souris() {
        let mut a = arbre(3);
        assert!(a.etirer(1, Dir::Droite, 1000.0, Z, E));
        assert_eq!((place(&a, 1).w.round(), place(&a, 2).x.round(), place(&a, 3).x.round()), (1000.0, 1010.0, 1010.0));
        // Par l'autre côté, depuis une fenêtre plus profonde.
        assert!(a.etirer(3, Dir::Gauche, 600.0, Z, E));
        assert_eq!((place(&a, 1).w.round(), place(&a, 3).x.round()), (590.0, 600.0));
        assert!(a.etirer(2, Dir::Bas, 300.0, Z, E));
        assert_eq!(place(&a, 3).y.round(), 310.0);
        // Le bord de l'écran ne bouge pas, et personne n'est écrasé.
        assert!(!a.etirer(1, Dir::Gauche, 50.0, Z, E) && !a.etirer(1, Dir::Bas, 50.0, Z, E));
        assert!(a.etirer(1, Dir::Droite, 5000.0, Z, E));
        assert!(place(&a, 2).w > 150.0);
        verifier(&a);
    }

    #[test]
    fn voisines() {
        let p = arbre(3).placer(Z, E);
        assert_eq!([Dir::Gauche, Dir::Droite, Dir::Haut, Dir::Bas].map(|d| voisine(&p, 3, d)), [Some(1), None, Some(2), None]);
        assert!(matches!(voisine(&p, 1, Dir::Droite), Some(2 | 3)));
        assert_eq!(voisine(&p, 2, Dir::Bas), Some(3));
        let z = Zone { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        assert_eq!([(5.0, 25.0), (95.0, 25.0), (50.0, 5.0), (50.0, 45.0)].map(|p| z.bord_proche(p.0, p.1)), [Dir::Gauche, Dir::Droite, Dir::Haut, Dir::Bas]);
    }

    #[test]
    fn courbes() {
        let droite = (0.3, 0.3, 0.7, 0.7);
        assert!((0..=10).all(|i| (courbe(droite, i as f32 / 10.0) - i as f32 / 10.0).abs() < 0.01));
        let rebond = (0.05, 0.9, 0.1, 1.05);
        assert_eq!((courbe(rebond, 0.0), courbe(rebond, 1.0)), (0.0, 1.0));
        assert!(courbe(rebond, 0.2) > 0.6 && (1..100).any(|i| courbe(rebond, i as f32 / 100.0) > 1.0));
    }
}
