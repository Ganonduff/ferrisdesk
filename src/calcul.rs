//! Les calculs tapés dans la recherche de la vue des applis : `125*1,2`, `20% de 50`, `(3+4)^2`.

use crate::config::Langue;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Signe {
    Nombre(f64),
    Plus,
    Moins,
    Fois,
    Par,
    Puissance,
    Pourcent,
    Ouvre,
    Ferme,
}

/// Un calcul fini : le résultat à montrer, et celui à copier (sans espaces).
#[derive(Clone, PartialEq, Debug)]
pub struct Resultat {
    pub montre: String,
    pub copie: String,
}

/// Rien si ce n'est pas un calcul complet : une recherche ordinaire, une date, un numéro…
pub fn calculer(t: &str, l: Langue) -> Option<Resultat> {
    let signes = lire(t, l)?;
    let nombres = signes.iter().filter(|s| matches!(s, Signe::Nombre(_))).count();
    // « -5 » ou « (12) » : rien à calculer.
    if nombres < 2 {
        return None;
    }
    let mut a = Analyse { s: &signes, i: 0 };
    let v = a.somme()?;
    (a.i == signes.len() && v.is_finite()).then(|| ecrire(v, l))
}

fn lire(t: &str, l: Langue) -> Option<Vec<Signe>> {
    let c: Vec<char> = t.trim().trim_end_matches('=').trim().to_lowercase().chars().collect();
    let mut v = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let mut pas = 1;
        let s = match c[i] {
            ' ' | '\u{a0}' | '\u{202f}' => {
                i += 1;
                continue;
            }
            '0'..='9' | ',' | '.' => {
                let mut n = String::new();
                while i < c.len() {
                    let suite = |j: usize| c.get(j).is_some_and(char::is_ascii_digit);
                    // « 1 500 » : une espace, puis trois chiffres exactement.
                    let millier = matches!(c[i], ' ' | '\u{a0}' | '\u{202f}') && (1..4).all(|k| suite(i + k)) && !suite(i + 4) && !n.contains([',', '.']);
                    match c[i] {
                        d if d.is_ascii_digit() || matches!(d, ',' | '.') => n.push(d),
                        _ if millier => {}
                        _ => break,
                    }
                    i += 1;
                }
                v.push(Signe::Nombre(nombre(&n, l)?));
                continue;
            }
            '+' => Signe::Plus,
            '-' | '−' | '–' => Signe::Moins,
            '*' if c.get(i + 1) == Some(&'*') => {
                pas = 2;
                Signe::Puissance
            }
            '*' | '×' | 'x' | '·' => Signe::Fois,
            '/' | '÷' | ':' => Signe::Par,
            '^' => Signe::Puissance,
            '%' => Signe::Pourcent,
            '(' => Signe::Ouvre,
            ')' => Signe::Ferme,
            // « 20 % de 50 »
            'd' | 'o' if v.last() == Some(&Signe::Pourcent) && matches!(c.get(i..i + 2), Some(['d', 'e'] | ['o', 'f'])) => {
                pas = 2;
                Signe::Fois
            }
            _ => return None,
        };
        v.push(s);
        i += pas;
    }
    Some(v)
}

fn nombre(n: &str, l: Langue) -> Option<f64> {
    // « 05/12 », « 06.12.34 » : une date ou un numéro, pas un calcul.
    if n.len() > 1 && n.starts_with('0') && n.as_bytes()[1].is_ascii_digit() {
        return None;
    }
    let groupes = |sep: char| {
        let mut p = n.split('.').next().unwrap_or("").split(sep);
        p.next().is_some_and(|x| (1..=3).contains(&x.len())) && p.all(|x| x.len() == 3)
    };
    let n = match (n.contains(','), n.contains('.')) {
        // La virgule sépare les milliers : « 1,234.5 », et « 1,234 » en anglais.
        (true, true) if groupes(',') => n.replace(',', ""),
        (true, false) if l == Langue::En && groupes(',') => n.replace(',', ""),
        _ => n.replace(',', "."),
    };
    n.parse().ok()
}

struct Analyse<'a> {
    s: &'a [Signe],
    i: usize,
}

impl Analyse<'_> {
    fn si(&mut self, s: Signe) -> bool {
        let oui = self.s.get(self.i) == Some(&s);
        self.i += oui as usize;
        oui
    }

    fn somme(&mut self) -> Option<f64> {
        let mut v = self.produit()?.0;
        loop {
            let sens = if self.si(Signe::Plus) {
                1.0
            } else if self.si(Signe::Moins) {
                -1.0
            } else {
                return Some(v);
            };
            // « 80 + 10 % » : dix pour cent de 80, comme sur une calculatrice.
            let (b, pourcent) = self.produit()?;
            v += sens * if pourcent { v * b } else { b };
        }
    }

    /// Sa valeur, et si c'est un simple pourcentage.
    fn produit(&mut self) -> Option<(f64, bool)> {
        let (mut v, mut pourcent) = self.signe()?;
        loop {
            if self.si(Signe::Fois) {
                v *= self.signe()?.0;
            } else if self.si(Signe::Par) {
                v /= self.signe()?.0;
            } else {
                return Some((v, pourcent));
            }
            pourcent = false;
        }
    }

    fn signe(&mut self) -> Option<(f64, bool)> {
        if self.si(Signe::Moins) {
            return self.signe().map(|(v, p)| (-v, p));
        }
        let mut v = match self.s.get(self.i)? {
            Signe::Nombre(n) => {
                self.i += 1;
                *n
            }
            Signe::Ouvre => {
                self.i += 1;
                let v = self.somme()?;
                // (La dernière parenthèse peut manquer : on est encore en train de taper.)
                if !self.si(Signe::Ferme) && self.i < self.s.len() {
                    return None;
                }
                v
            }
            _ => return None,
        };
        let pourcent = self.si(Signe::Pourcent);
        if pourcent {
            v /= 100.0;
        }
        if self.si(Signe::Puissance) {
            return Some((v.powf(self.signe()?.0), false));
        }
        Some((v, pourcent))
    }
}

fn ecrire(v: f64, l: Langue) -> Resultat {
    let (virgule, milliers) = if l == Langue::Fr { (",", "\u{a0}") } else { (".", ",") };
    if v != 0.0 && !(1e-9..1e15).contains(&v.abs()) {
        let t = format!("{v:.8e}");
        let (m, e) = t.split_once('e').unwrap_or((&t, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.').replace('.', virgule);
        return Resultat { montre: format!("{m} × 10^{e}"), copie: format!("{m}E{e}") };
    }
    // Douze chiffres utiles : 0,1 + 0,2 donne 0,3.
    let entiers = if v == 0.0 { 1 } else { v.abs().log10().floor() as i32 + 1 };
    let t = format!("{:.*}", (12 - entiers).clamp(0, 15) as usize, v);
    let t = if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.') } else { &t };
    let t = if t == "-0" { "0" } else { t };
    let (signe, t) = t.strip_prefix('-').map_or(("", t), |t| ("-", t));
    let (ent, dec) = t.split_once('.').map_or((t, String::new()), |(e, d)| (e, format!("{virgule}{d}")));
    let mut groupe = String::new();
    for (i, c) in ent.chars().enumerate() {
        if i > 0 && (ent.len() - i) % 3 == 0 {
            groupe.push_str(milliers);
        }
        groupe.push(c);
    }
    Resultat { montre: format!("{signe}{groupe}{dec}"), copie: format!("{signe}{ent}{dec}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculs() {
        let fr = |t: &str| calculer(t, Langue::Fr).map(|r| r.copie);
        for (t, r) in [
            ("125*1,2", "150"),
            ("0,1+0.2", "0,3"),
            ("2+3*4", "14"),
            ("(2+3)*4", "20"),
            ("(2+3", "5"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("3 x 4 =", "12"),
            ("1 500 + 2", "1502"),
            ("20% de 50", "10"),
            ("80 + 10%", "88"),
            ("80 - 10 %", "72"),
            ("100*5%", "5"),
            ("10/3", "3,33333333333"),
            ("10-2-3", "5"),
            ("2*-3", "-6"),
            ("1-1", "0"),
            ("999999999999999-1", "999999999999998"),
        ] {
            assert_eq!(fr(t).as_deref(), Some(r), "{t}");
        }
        for t in ["", "12", "-5", "2+", "1/0", "7-zip", "chrome", "x", "3x", "05/12/2026", "2026-12-05", "06 12 34 56 78", "1.2.3+1", "()", ")(", "2 3"] {
            assert_eq!(fr(t), None, "{t}");
        }
        assert_eq!(calculer("1000*1234,5", Langue::Fr).unwrap().montre, "1\u{a0}234\u{a0}500");
        let en = |t: &str| calculer(t, Langue::En).unwrap();
        assert_eq!((en("1,234*2").montre.as_str(), en("1,234*2").copie.as_str()), ("2,468", "2468"));
        assert_eq!(en("1,234.5+1").copie, "1235.5");
        assert_eq!(en("20% of 50").copie, "10");
        assert_eq!(fr("10^20*3").as_deref(), Some("3E20"));
    }
}
