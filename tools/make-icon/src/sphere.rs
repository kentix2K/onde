//! Logo de l'appli iPhone (maquette `docs/design/obsidienne-5-ecrans.png`) : une sphère
//! anthracite fendue par une onde noire, dont le bord s'allume en orange. Dessiné par calcul,
//! comme le logo du PC : deux courbes relevées sur la maquette, puis la distance de chaque
//! pixel à ces courbes.

type P = (f32, f32);
type Color = [f32; 3];

/// Bord haut de l'onde, de la pointe gauche à la pointe droite (sphère de rayon 1, y vers le
/// bas).
const TOP: [P; 12] = [
    (-0.888, 0.29),
    (-0.868, 0.19),
    (-0.79, 0.07),
    (-0.555, -0.115),
    (-0.395, -0.326),
    (-0.194, -0.536),
    (0.006, -0.65),
    (0.226, -0.69),
    (0.487, -0.64),
    (0.687, -0.517),
    (0.848, -0.326),
    (0.916, -0.088),
];
/// Bord bas, de la pointe droite à la pointe gauche.
const BOTTOM: [P; 13] = [
    (0.916, -0.088),
    (0.82, -0.138),
    (0.687, -0.153),
    (0.447, -0.085),
    (0.287, 0.045),
    (0.126, 0.268),
    (-0.034, 0.465),
    (-0.234, 0.613),
    (-0.435, 0.66),
    (-0.635, 0.62),
    (-0.79, 0.515),
    (-0.868, 0.40),
    (-0.888, 0.29),
];
/// Limite basse du pli clair, sous le bord bas (de gauche à droite).
const FOLD: [P; 7] = [
    (-0.60, 0.66),
    (-0.30, 0.665),
    (-0.03, 0.55),
    (0.206, 0.364),
    (0.447, 0.19),
    (0.727, 0.10),
    (1.02, 0.24),
];

const ORANGE: Color = [255.0, 116.0, 42.0];

/// Courbe lisse (Catmull-Rom) passant par les points donnés.
fn smooth(points: &[P]) -> Vec<P> {
    const STEPS: usize = 14;
    let at = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    let mut out = Vec::with_capacity(points.len() * STEPS);
    for i in 0..points.len() as isize - 1 {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for s in 0..STEPS {
            let t = s as f32 / STEPS as f32;
            let f = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t)
            };
            out.push((f(a.0, b.0, c.0, d.0), f(a.1, b.1, c.1, d.1)));
        }
    }
    out.push(at(points.len() as isize - 1));
    out
}

/// Distance de `p` à une ligne brisée, et position du point le plus proche (0 au début, 1 à la
/// fin).
fn nearest(p: P, line: &[P]) -> (f32, f32) {
    let mut best = (f32::MAX, 0.0);
    for (i, w) in line.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = (dx * dx + dy * dy).max(1e-12);
        let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
        let d = ((a.0 + t * dx - p.0).powi(2) + (a.1 + t * dy - p.1).powi(2)).sqrt();
        if d < best.0 {
            best = (d, (i as f32 + t) / (line.len() - 1) as f32);
        }
    }
    best
}

/// `p` est-il dans le contour fermé ? (nombre de bords croisés vers la droite)
fn inside(p: P, outline: &[P]) -> bool {
    let mut odd = false;
    for i in 0..outline.len() {
        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
            odd = !odd;
        }
    }
    odd
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn grey(v: f32) -> Color {
    [v, v, v * 1.015]
}

/// Dessine le logo dans un carré de `size` pixels ; la sphère en occupe `scale` (0 à 1).
/// `background` : couleur opaque derrière (icône d'app), sinon transparent.
pub fn render(size: u32, scale: f32, background: Option<Color>) -> Vec<u8> {
    let (top, bottom, fold) = (smooth(&TOP), smooth(&BOTTOM), smooth(&FOLD));
    let hole: Vec<P> = top.iter().chain(bottom.iter()).copied().collect();
    let half = size as f32 / 2.0;
    let radius = half * scale;
    // Un pixel, dans l'unité de la sphère.
    let px = 1.0 / radius;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = (
                (x as f32 + 0.5 - half) / radius,
                (y as f32 + 0.5 - half) / radius,
            );
            let r = (p.0 * p.0 + p.1 * p.1).sqrt();
            let cover = (0.5 - (r - 1.0) / px).clamp(0.0, 1.0);
            let mut c = [0.0; 3];
            if cover > 0.0 {
                let (dt, along_top) = nearest(p, &top);
                let (db, along_bottom) = nearest(p, &bottom);
                let (df, _) = nearest(p, &fold);
                let is_hole = inside(p, &hole);
                // Lumière venue du haut à gauche, plus vive tout au bord.
                let facing = ((-0.72 * p.0 - 0.69 * p.1) / r.max(0.001)).max(0.0);
                let edge = (-(1.0 - r).max(0.0) / 0.13).exp();
                let shell = 38.0
                    + 34.0 * step(0.9, -0.9, p.0 * 0.6 + p.1 * 0.8)
                    + 118.0 * facing.powi(3) * edge
                    + 22.0 * (-dt / 0.10).exp() * step(0.35, -0.4, p.0);
                // Moitié basse : presque noire, avec un pli clair sous l'onde.
                let fold_y = fold
                    .windows(2)
                    .find(|w| w[0].0 <= p.0 && p.0 <= w[1].0)
                    .map(|w| {
                        w[0].1 + (w[1].1 - w[0].1) * (p.0 - w[0].0) / (w[1].0 - w[0].0).max(1e-6)
                    });
                let is_low = fold_y.is_some_and(|fy| p.1 > fy) || (p.0 < -0.6 && p.1 > 0.5);
                let low = 17.0
                    + 11.0 * step(-0.6, 0.9, p.0) * (-df / 0.35).exp()
                    + 16.0 * edge * step(0.2, 1.0, p.1);
                let band = 42.0
                    + 74.0 * (-((p.0 - 0.12) / 0.34).powi(2)).exp()
                    + 16.0 * (-df / 0.05).exp();
                let below_wave = p.1 > bottom_at(&bottom, p.0) || (is_low && !is_hole);
                let body = if below_wave && p.0 > -0.80 {
                    let t = (0.5 + if is_low { df } else { -df } / (3.0 * px).max(0.012))
                        .clamp(0.0, 1.0);
                    let soft = step(-0.55, -0.05, p.0);
                    band * (1.0 - t) * soft + low * (1.0 - (1.0 - t) * soft)
                } else {
                    // Vers la pointe gauche, la coque s'assombrit jusqu'au bas.
                    shell * (1.0 - 0.72 * step(0.05, 0.65, p.1))
                };
                c = grey(body);
                // Bord extérieur : fin liseré.
                c = mix(c, grey(120.0), 0.35 * (-(1.0 - r).max(0.0) / 0.008).exp());
                // Liseré orange : tout le bord bas (il s'affine vers la droite), et la fin du
                // bord haut.
                let glow = step(0.10, 0.30, along_bottom);
                let width =
                    0.006 + 0.018 * step(0.25, 0.70, along_bottom) * step(1.0, 0.86, along_bottom);
                let ember = |d: f32, w: f32| {
                    (0.5 + (w - d) / (1.5 * px).max(0.006)).clamp(0.0, 1.0)
                        + 0.16 * (-(d / 0.045).powi(2)).exp()
                };
                if !is_hole {
                    c = mix(c, ORANGE, glow * ember(db, width));
                    let lit = step(0.80, 0.90, along_top);
                    c = mix(
                        c,
                        ORANGE,
                        lit * ember(dt, 0.004 + 0.012 * step(1.0, 0.92, along_top)),
                    );
                    let tip = step(0.05, 0.0, along_top);
                    c = mix(c, ORANGE, tip * ember(dt, 0.006));
                }
                // Onde : noire, bord adouci sur un pixel, reflet orange à peine visible.
                let d = dt.min(db);
                let signed = if is_hole { d } else { -d };
                let near = glow * 0.10 * (-(db / 0.05).powi(2)).exp();
                c = mix(c, mix([2.0, 2.0, 2.0], ORANGE, near), 0.5 + signed / px);
            }
            let (c, alpha) = match background {
                Some(b) => (mix(b, c, cover), 1.0),
                None => (c, cover),
            };
            out.extend(c.map(|v| v.round().clamp(0.0, 255.0) as u8));
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

/// Hauteur du bord bas à l'abscisse `x`. Au-delà de la pointe droite, il se prolonge à la même
/// hauteur ; avant la pointe gauche, rien n'est dessous.
fn bottom_at(bottom: &[P], x: f32) -> f32 {
    if let Some(tip) = bottom.first().filter(|tip| x > tip.0) {
        return tip.1 + (x - tip.0);
    }
    bottom
        .windows(2)
        .find(|w| w[1].0 <= x && x <= w[0].0)
        .map_or(f32::MAX, |w| {
            w[1].1 + (w[0].1 - w[1].1) * (x - w[1].0) / (w[0].0 - w[1].0).max(1e-6)
        })
}
