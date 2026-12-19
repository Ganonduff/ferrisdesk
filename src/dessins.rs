//! Les raccourcis système de l'îlot (Calculatrice, Terminal…), dessinés en couleurs :
//! de vrais petits objets pleins, lisibles même tout petits et sur n'importe quel fond.

use crate::render::Canvas;

/// Dessine l'icône de `id` dans le carré (x, y, taille). Faux si elle n'existe pas.
pub fn raccourci(c: &mut Canvas, id: &str, x: f32, y: f32, taille: f32, op: f32) -> bool {
    // Tout est décrit dans un carré de 32 unités.
    let u = taille / 32.0;
    let boite = |c: &mut Canvas, (bx, by, bw, bh): (f32, f32, f32, f32), r: f32, rgb: [u8; 3]| c.fill_round_rect(x + bx * u, y + by * u, bw * u, bh * u, r * u, rgb, op);
    let trait_ = |c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), w: f32, rgb: [u8; 3]| c.line(x + x0 * u, y + y0 * u, x + x1 * u, y + y1 * u, w * u, rgb, op);
    match id {
        "sys:calc" => {
            boite(c, (4.0, 1.0, 24.0, 30.0), 4.5, [58, 66, 84]);
            boite(c, (7.0, 4.0, 18.0, 7.5), 1.8, [176, 232, 196]);
            // Le nombre affiché, à droite de l'écran.
            boite(c, (19.6, 6.0, 1.7, 3.6), 0.6, [34, 84, 60]);
            boite(c, (22.0, 6.0, 1.7, 3.6), 0.6, [34, 84, 60]);
            for l in 0..3 {
                for k in 0..3 {
                    let rgb = if k == 2 { [255, 149, 0] } else { [236, 240, 247] };
                    boite(c, (7.0 + k as f32 * 6.5, 14.0 + l as f32 * 5.0, 5.0, 3.8), 1.2, rgb);
                }
            }
        }
        "sys:taskmgr" => {
            boite(c, (1.0, 3.0, 30.0, 26.0), 4.5, [20, 62, 92]);
            for (k, (h, rgb)) in [(8.0, [64, 196, 255]), (14.0, [72, 214, 130]), (11.0, [255, 190, 46]), (19.0, [255, 99, 88])].into_iter().enumerate() {
                boite(c, (5.0 + k as f32 * 5.8, 25.5 - h, 4.4, h), 1.2, rgb);
            }
        }
        "sys:desktop" => {
            boite(c, (12.5, 23.0, 7.0, 6.0), 0.0, [150, 160, 176]);
            boite(c, (8.0, 27.5, 16.0, 3.0), 1.5, [188, 197, 211]);
            boite(c, (1.0, 3.0, 30.0, 21.5), 3.5, [52, 60, 76]);
            // Un paysage sur l'écran : ciel, soleil, colline.
            boite(c, (3.2, 5.2, 25.6, 17.0), 1.8, [72, 168, 245]);
            boite(c, (20.0, 7.6, 5.4, 5.4), 2.7, [255, 214, 74]);
            boite(c, (3.2, 17.0, 25.6, 5.2), 1.8, [70, 188, 110]);
            boite(c, (6.0, 13.6, 11.0, 8.6), 4.3, [70, 188, 110]);
        }
        "sys:explorer" => {
            boite(c, (1.0, 4.0, 14.0, 10.0), 3.0, [226, 150, 22]);
            boite(c, (1.0, 7.0, 30.0, 20.0), 3.0, [226, 150, 22]);
            // Une feuille dépasse du dossier.
            boite(c, (5.0, 8.6, 22.0, 10.0), 1.4, [250, 250, 252]);
            boite(c, (1.0, 12.0, 30.0, 17.0), 3.0, [255, 204, 70]);
            boite(c, (10.0, 22.5, 12.0, 3.4), 1.7, [58, 150, 240]);
        }
        "sys:terminal" => {
            boite(c, (1.0, 3.0, 30.0, 26.0), 4.5, [34, 50, 84]);
            boite(c, (1.0, 3.0, 30.0, 8.0), 4.0, [112, 128, 162]);
            boite(c, (1.0, 8.5, 30.0, 4.0), 0.0, [34, 50, 84]);
            for (k, rgb) in [[255, 99, 88], [255, 190, 46], [72, 214, 130]].into_iter().enumerate() {
                boite(c, (4.2 + k as f32 * 3.8, 4.5, 2.6, 2.6), 1.3, rgb);
            }
            trait_(c, (7.0, 14.5, 12.0, 19.0), 2.8, [110, 236, 150]);
            trait_(c, (12.0, 19.0, 7.0, 23.5), 2.8, [110, 236, 150]);
            trait_(c, (15.5, 23.5, 23.0, 23.5), 2.8, [240, 244, 250]);
        }
        "sys:settings" => {
            // Une roue dentée pleine, avec un moyeu bleu.
            let (rgb, d) = ([158, 170, 190], 12.6);
            for k in 0..4 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let (cx, cy) = (a.cos() * d, a.sin() * d);
                trait_(c, (16.0 - cx, 16.0 - cy, 16.0 + cx, 16.0 + cy), 6.0, rgb);
            }
            boite(c, (5.2, 5.2, 21.6, 21.6), 10.8, rgb);
            boite(c, (8.6, 8.6, 14.8, 14.8), 7.4, [74, 86, 108]);
            boite(c, (11.4, 11.4, 9.2, 9.2), 4.6, [64, 160, 255]);
        }
        "sys:capture" => {
            // Un appareil photo : flash, boîtier, objectif.
            boite(c, (10.0, 4.5, 12.0, 8.0), 2.5, [104, 118, 146]);
            boite(c, (1.0, 8.0, 30.0, 20.0), 4.5, [104, 118, 146]);
            boite(c, (1.0, 13.0, 30.0, 10.5), 0.0, [62, 72, 94]);
            boite(c, (24.4, 10.0, 3.8, 2.4), 1.0, [255, 214, 74]);
            boite(c, (8.0, 10.2, 16.0, 16.0), 8.0, [238, 242, 248]);
            boite(c, (10.0, 12.2, 12.0, 12.0), 6.0, [30, 104, 214]);
            boite(c, (12.4, 14.6, 7.2, 7.2), 3.6, [92, 190, 255]);
            boite(c, (13.4, 15.2, 2.8, 2.8), 1.4, [255, 255, 255]);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les icônes en grand et en petit, sur fond sombre, clair et coloré :
    /// `FERRISDESK_RENDU=dossier cargo test rendu_dessins -- --ignored`
    #[test]
    #[ignore]
    fn rendu_dessins() {
        let mut c = Canvas::new(820, 330);
        let ids = ["sys:calc", "sys:taskmgr", "sys:desktop", "sys:explorer", "sys:terminal", "sys:capture", "sys:settings"];
        for (l, fond) in [[42, 42, 46], [246, 246, 248], [110, 40, 8]].into_iter().enumerate() {
            let y = l as f32 * 110.0;
            c.fill_round_rect(0.0, y, 820.0, 110.0, 0.0, fond, 1.0);
            for (i, id) in ids.iter().enumerate() {
                let x = 14.0 + i as f32 * 114.0;
                assert!(raccourci(&mut c, id, x, y + 20.0, 64.0, 1.0));
                raccourci(&mut c, id, x + 72.0, y + 34.0, 22.0, 1.0);
            }
        }
        crate::render::enregistrer(&c, "dessins");
    }
}
