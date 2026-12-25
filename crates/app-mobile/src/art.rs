//! Images calculées, dans l'esprit de la maquette (`docs/design/obsidienne-5-ecrans.png`) :
//! noir et blanc, lumière rasante, et l'orange de l'appli en touche. Elles illustrent les
//! favoris et les playlists ([`motif`]) et les albums sans pochette ([`render`]).
//!
//! - **Déterministe** : même numéro ou même graine, même image, partout.
//! - **Sans dépendance** : chaque pixel est calculé à la main.
//! - **Hors du thread UI** : appelé par le thread des pochettes (`covers_ui.rs`).
//!
//! Les images sont carrées mais montrées aussi en format large (cartes de l'Accueil) : ce qui
//! compte est tenu dans la bande centrale (de 0,15 à 0,85 en hauteur).

use onde_library::covers::Rgb;
use onde_library::{AlbumId, Library};

type Color = [f32; 3];

const NIGHT: Color = [13.0, 13.0, 13.0];
const ASH: Color = [34.0, 34.0, 35.0];
const SILVER: Color = [150.0, 150.0, 152.0];
const WHITE: Color = [236.0, 236.0, 238.0];
const ORANGE: Color = [255.0, 122.0, 54.0];

/// Les dessins, dans l'ordre des cartes de la maquette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    /// « Favoris » : larges vagues qui montent vers la droite.
    Waves,
    /// « Nuit » : bord éclairé d'une planète.
    Planet,
    /// « Énergie » : une ligne orange incandescente.
    Ember,
    /// « Calme » : voiles de soie.
    Silk,
    /// « Horizon » : montagne.
    Peak,
    /// Grande carte : crête sous un petit soleil orange.
    Dusk,
}

const SCENES: [Scene; 6] = [
    Scene::Waves,
    Scene::Planet,
    Scene::Ember,
    Scene::Silk,
    Scene::Peak,
    Scene::Dusk,
];

/// Numéro du motif « crête et soleil » (grande carte de l'Accueil quand rien n'est en cours).
pub const DUSK: u32 = 5;

/// Motif numéro `n` : 0 les favoris, puis une playlist après l'autre. Les six premiers sont
/// ceux de la maquette ; ensuite les mêmes scènes, dessinées autrement.
pub fn motif(n: u32, size: u32) -> Rgb {
    let scene = SCENES[n as usize % SCENES.len()];
    draw(scene, u64::from(n) / SCENES.len() as u64, size)
}

/// Pochette d'un album sans image, pour la graine donnée ([`seed_for`]).
pub fn render(seed: u64, size: u32) -> Rgb {
    let mut rng = Rng(seed);
    let scene = SCENES[(rng.next() % SCENES.len() as u64) as usize];
    draw(scene, rng.next() | 1, size)
}

/// Graine d'un album : empreinte FNV-1a de son titre et de son artiste. Un album sans titre
/// (morceaux sans métadonnées regroupés) prend le titre de son premier morceau.
pub fn seed_for(lib: &Library, album: AlbumId) -> u64 {
    let (mut title, mut artist) = lib
        .album(album)
        .map_or(("", ""), |a| (lib.str(a.title), lib.str(a.artist)));
    if title.is_empty()
        && let Some(t) = lib
            .album_tracks(album)
            .first()
            .and_then(|&id| lib.track(id))
    {
        title = lib.str(t.title);
        if artist.is_empty() {
            artist = lib.str(t.artist);
        }
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in title.bytes().chain([0x1f]).chain(artist.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Suite pseudo-aléatoire (SplitMix64) : mêmes valeurs pour une même graine, partout.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Nombre entre `-amount` et `amount`.
    fn around(&mut self, amount: f32) -> f32 {
        // 24 bits : exactement représentables en `f32`.
        let unit = (self.next() >> 40) as f32 / (1u32 << 24) as f32;
        (unit * 2.0 - 1.0) * amount
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Passage doux de 0 à 1 quand `x` va de `a` à `b`.
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Cloche de largeur `w` autour de 0.
fn bell(x: f32, w: f32) -> f32 {
    (-(x / w).powi(2)).exp()
}

/// Bruit lisse à deux dimensions (valeurs de 0 à 1).
struct Noise(u64);

impl Noise {
    fn cell(&self, x: i32, y: i32) -> f32 {
        let key = (u64::from(x as u32) << 32) | u64::from(y as u32);
        let h = Rng(self.0 ^ key.wrapping_mul(0x9e37_79b9_7f4a_7c15)).next();
        (h >> 40) as f32 / (1u32 << 24) as f32
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let (xi, yi) = (x.floor(), y.floor());
        let (fx, fy) = (smoothstep(0.0, 1.0, x - xi), smoothstep(0.0, 1.0, y - yi));
        let (i, j) = (xi as i32, yi as i32);
        let top = self.cell(i, j) + (self.cell(i + 1, j) - self.cell(i, j)) * fx;
        let low = self.cell(i, j + 1) + (self.cell(i + 1, j + 1) - self.cell(i, j + 1)) * fx;
        top + (low - top) * fy
    }

    /// Somme d'octaves (0 à 1 environ).
    fn fractal(&self, x: f32, y: f32, octaves: u32) -> f32 {
        let (mut sum, mut amp, mut scale, mut total) = (0.0, 1.0, 1.0, 0.0);
        for o in 0..octaves {
            let shift = o as f32 * 17.3;
            sum += amp * self.at(x * scale + shift, y * scale - shift);
            total += amp;
            amp *= 0.5;
            scale *= 2.03;
        }
        sum / total
    }

    /// Arêtes vives : roches et névés.
    fn ridged(&self, x: f32, y: f32, octaves: u32) -> f32 {
        let (mut sum, mut amp, mut scale, mut total) = (0.0, 1.0, 1.0, 0.0);
        for o in 0..octaves {
            let shift = o as f32 * 9.7;
            let n = 1.0 - (2.0 * self.at(x * scale + shift, y * scale + shift) - 1.0).abs();
            sum += amp * n * n;
            total += amp;
            amp *= 0.55;
            scale *= 2.1;
        }
        sum / total
    }
}

/// Une nappe : tout ce qui est sous `crest`, éclairé le long de la crête.
struct Sheet {
    base: f32,
    rise: f32,
    bend: f32,
    center: f32,
    ripple: f32,
    phase: f32,
    light: f32,
    depth: f32,
    /// Abscisse où la lumière est la plus forte, et sa largeur.
    lit_at: f32,
    lit_width: f32,
}

impl Sheet {
    /// Hauteur de la crête (0 en haut, 1 en bas) : une montée en S et une ondulation.
    fn crest(&self, u: f32) -> f32 {
        let s = ((u - self.center) * self.bend).tanh();
        self.base - self.rise * s
            + self.ripple * (std::f32::consts::TAU * (u * 0.8 + self.phase)).sin()
    }
}

fn sheets(scene: Scene, rng: &mut Rng, wobble: f32) -> Vec<Sheet> {
    let mut sheet = |base, rise, center, ripple, phase, light, depth, lit_at| Sheet {
        base: base + rng.around(0.05 * wobble),
        rise: rise * (1.0 + rng.around(0.3 * wobble)),
        bend: 2.6 + rng.around(0.8 * wobble),
        center: center + rng.around(0.15 * wobble),
        ripple: ripple * (1.0 + rng.around(0.6 * wobble)),
        phase: phase + rng.around(0.3 * wobble),
        light,
        depth,
        lit_at: lit_at + rng.around(0.2 * wobble),
        lit_width: 0.62,
    };
    match scene {
        Scene::Silk => vec![
            sheet(0.26, 0.06, 0.55, 0.035, 0.30, 0.55, 0.12, 0.8),
            sheet(0.40, 0.13, 0.78, 0.030, 0.62, 0.95, 0.15, 0.62),
            sheet(0.60, 0.00, 0.50, 0.040, 0.10, 0.70, 0.12, 0.28),
            sheet(0.78, 0.05, 0.60, 0.030, 0.45, 0.16, 0.12, 0.6),
        ],
        _ => vec![
            sheet(0.27, 0.22, 0.38, 0.012, 0.20, 0.78, 0.17, 0.45),
            sheet(0.55, 0.22, 0.52, 0.012, 0.35, 1.0, 0.15, 0.80),
            sheet(0.80, 0.19, 0.66, 0.012, 0.55, 0.62, 0.12, 0.95),
        ],
    }
}

/// Dessine une scène de côté `size` pixels (au moins 8). `variant` 0 : telle que sur la
/// maquette ; autre valeur : la même scène, autrement placée.
fn draw(scene: Scene, variant: u64, size: u32) -> Rgb {
    let size = size.max(8);
    let n = size as usize;
    let mut rng = Rng(variant.wrapping_mul(0x5851_f42d_4c95_7f2d) ^ 0x0b51_d1a4);
    let wobble = if variant == 0 { 0.0 } else { 1.0 };
    let noise = Noise(rng.next());
    let (dx, dy, dr) = (
        rng.around(0.12) * wobble,
        rng.around(0.06) * wobble,
        rng.around(0.12) * wobble,
    );
    let sheets = match scene {
        Scene::Waves | Scene::Silk => sheets(scene, &mut rng, wobble),
        _ => Vec::new(),
    };
    let step = 1.0 / n as f32;
    let soft = 1.5 * step;

    // Ligne d'horizon des montagnes, une fois par colonne.
    let ridges: Vec<(f32, f32)> = (0..n)
        .map(|x| {
            let u = (x as f32 + 0.5) * step;
            match scene {
                Scene::Peak => {
                    let peak = 0.62 + dx;
                    let slope = if u < peak { 0.72 } else { 0.95 };
                    let far = 0.27
                        + dy
                        + slope * (u - peak).abs().powf(1.12)
                        + 0.10 * (noise.fractal(u * 7.0, 3.0, 5) - 0.5);
                    (far, 0.80 + 0.12 * (noise.fractal(u * 4.0, 9.0, 4) - 0.5))
                }
                _ => {
                    let summit = 0.27 + dx;
                    let fall = if u < summit { 0.34 } else { 0.36 };
                    let far = 0.36
                        + dy
                        + fall * (u - summit).abs()
                        + 0.07 * (noise.fractal(u * 8.0, 3.0, 5) - 0.5);
                    let near = 0.80 - 0.18 * smoothstep(0.35, 1.0, u)
                        + 0.05 * (noise.fractal(u * 6.0, 9.0, 4) - 0.5);
                    (far, near)
                }
            }
        })
        .collect();

    let mut pixels = Vec::with_capacity(n * n * 3);
    for y in 0..n {
        let v = (y as f32 + 0.5) * step;
        for (x, &(far, near)) in ridges.iter().enumerate() {
            let u = (x as f32 + 0.5) * step;
            let c = match scene {
                Scene::Waves | Scene::Silk => {
                    let mut c = mix(ASH, NIGHT, v * 1.1);
                    for w in &sheets {
                        let below = v - w.crest(u);
                        if below > -soft {
                            let lit = 0.25 + 0.75 * bell(u - w.lit_at, w.lit_width);
                            let edge = 0.35 * bell(below, 0.012)
                                + 0.65 * (-below.max(0.0) / w.depth).exp();
                            let body = mix(NIGHT, SILVER, w.light * lit * edge);
                            c = mix(c, body, smoothstep(-soft, soft, below));
                        }
                    }
                    c
                }
                Scene::Planet => {
                    let (cx, cy, r) = (0.80 + dx, 0.86 + dy, 0.68 + 0.5 * dr);
                    let (px, py) = (u - cx, v - cy);
                    let d = (px * px + py * py).sqrt();
                    let sky = mix(ASH, NIGHT, 0.35 + 0.65 * v);
                    let inside = r - d;
                    // Lumière venue du haut à gauche.
                    let facing = ((-0.64 * px - 0.77 * py) / d.max(0.001)).max(0.0);
                    let grain = 0.8 + 0.4 * noise.fractal(u * 26.0, v * 26.0, 3);
                    let rim = 0.62 * (-inside.max(0.0) / 0.035).exp()
                        + 0.34 * (-inside.max(0.0) / 0.12).exp() * grain;
                    let ground = mix(NIGHT, WHITE, facing.powi(3) * rim);
                    let halo = 0.10 * facing.powi(3) * bell(inside.min(0.0), 0.09);
                    mix(
                        mix(sky, WHITE, halo),
                        ground,
                        smoothstep(-soft, soft, inside),
                    )
                }
                Scene::Ember => {
                    // Courbe qui accélère vers le haut à droite.
                    let t = u + dx;
                    let line = 0.80 + dy - 0.30 * t - (0.32 + dr) * t.max(0.0).powi(2);
                    let off = v - line;
                    // Écart perpendiculaire à la courbe.
                    let slope = 0.30 + 2.0 * (0.32 + dr) * t.max(0.0);
                    let near = off / (1.0 + slope * slope).sqrt();
                    let c = mix(
                        mix(ASH, NIGHT, 0.4 + v),
                        NIGHT,
                        smoothstep(-0.02, 0.05, near) * 0.7,
                    );
                    let heat = 0.35 + 0.65 * smoothstep(0.05, 0.9, u);
                    let glow = if near < 0.0 {
                        0.42 * bell(near, 0.10)
                    } else {
                        0.5 * bell(near, 0.045)
                    };
                    let c = mix(c, ORANGE, glow * heat * 0.8);
                    let core = bell(near, 0.0105 + soft * 0.3);
                    let c = mix(c, ORANGE, core * heat);
                    mix(c, [255.0, 196.0, 150.0], bell(near, 0.005) * heat * 0.6)
                }
                Scene::Peak | Scene::Dusk => {
                    let dusk = scene == Scene::Dusk;
                    let cloud = noise.fractal(u * 3.0 + 5.0, v * 5.0, 4);
                    let mut c = if dusk {
                        mix([46.0, 46.0, 48.0], [82.0, 82.0, 84.0], v * 1.2)
                    } else {
                        let glow = bell(u - 0.2, 0.5) * bell(v - 0.5, 0.35);
                        mix([44.0; 3], [176.0; 3], 0.9 * glow * (0.5 + cloud))
                    };
                    if dusk {
                        let d = ((u - 0.78 + dx).powi(2) + (v - 0.29).powi(2)).sqrt();
                        c = mix(c, ORANGE, 0.35 * bell(d, 0.075));
                        c = mix(
                            c,
                            [255.0, 146.0, 70.0],
                            smoothstep(0.026 + soft, 0.026 - soft, d),
                        );
                    }
                    let below = v - far;
                    if below > -soft {
                        // Neige en traînées dans le sens de la pente, plus vives près de la crête.
                        let tilt = if dusk {
                            -0.55
                        } else if u < 0.62 + dx {
                            0.9
                        } else {
                            -0.9
                        };
                        let streak =
                            noise.ridged(u * 6.0 + tilt * v * 5.0, v * 13.0 + tilt * u * 7.0, 5);
                        let fine = noise.fractal(u * 40.0, v * 40.0, 3);
                        let snow = smoothstep(0.50, 0.92, streak) * (0.55 + 0.7 * fine);
                        let reach = if dusk { 0.26 } else { 0.42 };
                        let side = if dusk { smoothstep(0.12, 0.5, u) } else { 0.75 };
                        let lit = snow * (-below.max(0.0) / reach).exp() * side;
                        let rock = mix([18.0; 3], WHITE, lit * 0.85 + 0.07 * fine);
                        c = mix(c, rock, smoothstep(-soft, soft, below));
                    }
                    let front = v - near;
                    if front > -soft {
                        c = mix(c, [11.0; 3], smoothstep(-soft, soft, front));
                    }
                    c
                }
            };
            // Un grain infime évite les bandes dans les dégradés sombres.
            let grain = noise.cell(x as i32, y as i32 + 7919) - 0.5;
            pixels.extend(c.map(|k| (k + grain * 1.6).round().clamp(0.0, 255.0) as u8));
        }
    }
    Rgb {
        width: size,
        height: size,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_picture() {
        let a = render(42, 64);
        assert_eq!((a.width, a.height), (64, 64));
        assert_eq!(a.pixels.len(), 64 * 64 * 3);
        assert_eq!(a.pixels, render(42, 64).pixels);
        assert_ne!(render(1, 32).pixels, render(2, 32).pixels);
    }

    #[test]
    fn motifs_differ_and_stay_dark() {
        let all: Vec<Rgb> = (0..12).map(|n| motif(n, 48)).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all.iter().skip(i + 1).all(|b| a.pixels != b.pixels), "{i}");
            // Un nom écrit en blanc doit rester lisible par-dessus.
            let mean = a.pixels.iter().map(|&v| u32::from(v)).sum::<u32>() / a.pixels.len() as u32;
            assert!(mean < 90, "motif {i} trop clair : {mean}");
        }
    }

    #[test]
    fn tiny_sizes_are_clamped() {
        let a = render(7, 0);
        assert_eq!(a.pixels.len(), (a.width * a.height * 3) as usize);
        assert!(a.width >= 8);
    }

    #[test]
    fn seed_depends_on_title_and_artist() {
        // Bibliothèque vide : album inconnu, graine de la chaîne vide, sans plantage.
        let lib = Library::default();
        assert_eq!(seed_for(&lib, 0), seed_for(&lib, 3));
    }

    /// Planche des motifs, pour les regarder : `ONDE_ART_SHEET=planche.bmp cargo test -p
    /// onde-mobile sheet`.
    #[test]
    fn sheet() {
        let Some(out) = std::env::var_os("ONDE_ART_SHEET") else {
            return;
        };
        let side = 240usize;
        let shots: Vec<Rgb> = (0..12).map(|n| motif(n, side as u32)).collect();
        let (w, h) = (side * 6, side * 2);
        let mut bmp = Vec::new();
        bmp.extend(b"BM");
        for v in [54 + w * h * 3, 0, 54, 40, w, h] {
            bmp.extend((v as u32).to_le_bytes());
        }
        bmp.extend([1, 0, 24, 0]);
        bmp.extend([0u8; 24]);
        for y in (0..h).rev() {
            for x in 0..w {
                let img = &shots[y / side * 6 + x / side];
                let at = ((y % side) * side + x % side) * 3;
                bmp.extend([img.pixels[at + 2], img.pixels[at + 1], img.pixels[at]]);
            }
        }
        let _ = std::fs::write(out, bmp);
    }
}
