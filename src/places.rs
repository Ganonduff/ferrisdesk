//! La place de chaque élément dans la réserve (sous le rabat).
//!
//! Les cases sont numérotées du coin vers l'extérieur, diagonale par diagonale : un numéro
//! désigne toujours le même endroit, même si le rabat s'agrandit ou change de coin.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::stash;

#[derive(Default)]
pub struct Places {
    /// Nom du fichier -> numéro de case.
    memo: HashMap<String, usize>,
}

fn fichier() -> PathBuf {
    stash::app_dir().join("rabat.json")
}

/// Cases où l'on peut poser un élément. S'il y a trop d'éléments, la dernière case
/// affiche « +N ».
pub fn utilisables(nb: usize, cases: usize) -> usize {
    if nb > cases { cases.saturating_sub(1) } else { cases }
}

impl Places {
    pub fn charger() -> Self {
        let memo = std::fs::read_to_string(fichier()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { memo }
    }

    pub fn enregistrer(&self) {
        if let Ok(t) = serde_json::to_string_pretty(&self.memo) {
            let _ = std::fs::write(fichier(), t);
        }
    }

    /// Case de chaque élément (None : pas de place). Ceux qui ont déjà une place la gardent ;
    /// les autres prennent la première case libre. Le booléen dit s'il faut enregistrer.
    pub fn attribuer(&mut self, noms: &[String], cases: usize) -> (Vec<Option<usize>>, bool) {
        let n = utilisables(noms.len(), cases);
        let mut prise = vec![false; n];
        let mut out: Vec<Option<usize>> = vec![None; noms.len()];
        for (i, nom) in noms.iter().enumerate() {
            if let Some(&c) = self.memo.get(nom) {
                if c < n && !prise[c] {
                    prise[c] = true;
                    out[i] = Some(c);
                }
            }
        }
        let mut change = false;
        for (i, nom) in noms.iter().enumerate() {
            if out[i].is_some() {
                continue;
            }
            let Some(c) = prise.iter().position(|p| !p) else { break };
            prise[c] = true;
            out[i] = Some(c);
            // Une place devenue hors du rabat (rabat rapetissé) reste en mémoire pour plus tard.
            if self.memo.get(nom).is_none_or(|&v| v < n) {
                self.memo.insert(nom.clone(), c);
                change = true;
            }
        }
        (out, change)
    }

    /// Pose l'élément `i` dans la case `c`. Si elle est occupée, les deux s'échangent.
    pub fn poser(&mut self, noms: &[String], places: &mut [Option<usize>], i: usize, c: usize) {
        if let Some(j) = places.iter().position(|p| *p == Some(c)).filter(|&j| j != i) {
            places[j] = places[i];
            match places[i] {
                Some(v) => self.memo.insert(noms[j].clone(), v),
                None => self.memo.remove(&noms[j]),
            };
        }
        places[i] = Some(c);
        self.memo.insert(noms[i].clone(), c);
    }

    /// Oublie les éléments qui ne sont plus dans la réserve.
    pub fn oublier_absents(&mut self, noms: &[String]) {
        self.memo.retain(|k, _| noms.contains(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noms(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn chacun_garde_sa_place() {
        let mut p = Places::default();
        let n = noms("a b c");
        let (mut v, change) = p.attribuer(&n, 10);
        assert_eq!((v.clone(), change), (vec![Some(0), Some(1), Some(2)], true));
        p.poser(&n, &mut v, 0, 7);
        // L'ordre de lecture change et « b » s'en va : les autres ne bougent pas.
        assert_eq!(p.attribuer(&noms("c a"), 10), (vec![Some(2), Some(7)], false));
        // Un nouveau prend le premier trou.
        assert_eq!(p.attribuer(&noms("d c a"), 10).0, vec![Some(0), Some(2), Some(7)]);
    }

    #[test]
    fn case_occupee_echange() {
        let mut p = Places::default();
        let n = noms("a b");
        let (mut v, _) = p.attribuer(&n, 5);
        p.poser(&n, &mut v, 0, 1);
        assert_eq!(v, vec![Some(1), Some(0)]);
        assert_eq!(p.attribuer(&n, 5), (v, false));
    }

    #[test]
    fn rabat_rapetisse_puis_agrandi() {
        let mut p = Places::default();
        let n = noms("a b");
        let (mut v, _) = p.attribuer(&n, 10);
        p.poser(&n, &mut v, 0, 8);
        assert_eq!(p.attribuer(&n, 3).0, vec![Some(0), Some(1)]);
        assert_eq!(p.attribuer(&n, 10).0, vec![Some(8), Some(1)]);
    }

    #[test]
    fn trop_d_elements() {
        let mut p = Places::default();
        let v = p.attribuer(&noms("a b c d"), 3).0;
        assert_eq!(v, vec![Some(0), Some(1), None, None]); // la case 2 affiche « +2 »
        assert_eq!(p.attribuer(&noms("a"), 0).0, vec![None]);
    }
}
