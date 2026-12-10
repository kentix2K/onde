//! Pochettes par défaut, calculées : un ciel en dégradé, une petite lune et quelques vagues
//! (thème « Glace »). Pour les albums sans image.
//!
//! - **Déterministe** : le dessin ne dépend que d'une graine tirée du titre et de l'artiste
//!   de l'album ([`seed_for`]) ; le même album a toujours la même pochette, d'un lancement à
//!   l'autre et d'un appareil à l'autre.
//! - **Sans dépendance** : chaque pixel est calculé à la main (quelques sinus par colonne).
//! - **Hors du thread UI** : appelé par le thread de chargement des pochettes
//!   (`covers_ui.rs`), en petite taille ; le cache d'images plafonné s'occupe du reste.

use onde_library::covers::Rgb;
use onde_library::{AlbumId, Library};

type Color = [f32; 3];

/// Une ambiance : couleurs du ciel (haut, bas), des vagues (lointaine, proche), de leur
/// crête et de la lune.
#[derive(Debug, Clone, Copy)]
pub struct Mood {
    pub sky_top: [u8; 3],
    pub sky_bottom: [u8; 3],
    pub wave_far: [u8; 3],
    pub wave_near: [u8; 3],
    pub crest: [u8; 3],
    pub moon: [u8; 3],
}

/// Les ambiances d'un thème ; la graine en choisit une.
#[derive(Debug, Clone, Copy)]
pub struct ArtStyle {
    pub moods: [Mood; 3],
}

impl ArtStyle {
    /// Glace : les trois ambiances des illustrations des maquettes (couleurs relevées sur
    /// `docs/design/`) : ciel pâle, bleu vif, bleu nuit.
    pub const GLACE: ArtStyle = ArtStyle {
        moods: [
            Mood {
                sky_top: [0xb0, 0xd6, 0xf7],
                sky_bottom: [0x72, 0xb0, 0xf0],
                wave_far: [0x8c, 0xca, 0xfb],
                wave_near: [0x55, 0xa3, 0xf2],
                crest: [0xd6, 0xef, 0xff],
                moon: [0xd2, 0xe9, 0xfc],
            },
            Mood {
                sky_top: [0x24, 0x63, 0xbf],
                sky_bottom: [0x3a, 0x7a, 0xd6],
                wave_far: [0x7a, 0xb2, 0xf5],
                wave_near: [0x2a, 0x6b, 0xd0],
                crest: [0xb9, 0xdc, 0xff],
                moon: [0xd4, 0xe8, 0xff],
            },
            Mood {
                sky_top: [0x0a, 0x38, 0x88],
                sky_bottom: [0x12, 0x46, 0x9e],
                wave_far: [0x5a, 0x84, 0xde],
                wave_near: [0x0b, 0x2f, 0x7c],
                crest: [0xa9, 0xc4, 0xff],
                moon: [0xc9, 0xdc, 0xff],
            },
        ],
    };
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

    /// Nombre entre `lo` et `hi`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        // 24 bits : exactement représentables en `f32`.
        let unit = (self.next() >> 40) as f32 / (1u32 << 24) as f32;
        lo + (hi - lo) * unit
    }
}

fn color(c: [u8; 3]) -> Color {
    [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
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

/// Une vague : une nappe translucide sous une ligne de crête large et douce (deux sinus).
struct Wave {
    base: f32,
    amp: f32,
    freq: f32,
    phase: f32,
    freq2: f32,
    phase2: f32,
    body: Color,
    opacity: f32,
}

impl Wave {
    /// Hauteur de la crête (0 en haut, 1 en bas) à l'abscisse `u` (0 à 1).
    fn crest(&self, u: f32) -> f32 {
        const TAU: f32 = std::f32::consts::TAU;
        self.base
            + self.amp * (TAU * (self.freq * u + self.phase)).sin()
            + 0.3 * self.amp * (TAU * (self.freq2 * u + self.phase2)).sin()
    }
}

/// Dessine la pochette de côté `size` pixels (au moins 8) pour la graine donnée.
pub fn render(seed: u64, size: u32, style: &ArtStyle) -> Rgb {
    let size = size.max(8);
    let n = size as usize;
    let mut rng = Rng(seed);
    let mood = style.moods[(rng.next() % style.moods.len() as u64) as usize];
    let (sky_top, sky_bottom) = (color(mood.sky_top), color(mood.sky_bottom));
    let (crest, moon) = (color(mood.crest), color(mood.moon));

    // Lune : à gauche ou à droite, dans le tiers haut.
    let moon_x = if rng.next() & 1 == 0 {
        rng.range(0.24, 0.38)
    } else {
        rng.range(0.62, 0.76)
    };
    let moon_y = rng.range(0.22, 0.36);
    let moon_r = rng.range(0.085, 0.115);
    // Lueur du ciel, du côté opposé à la lune.
    let glow_x = 1.0 - moon_x + rng.range(-0.1, 0.1);

    // Trois ou quatre nappes, de la plus lointaine (haute, claire) à la plus proche. Larges
    // et de grande amplitude : elles se croisent, comme sur les illustrations.
    let count = 3 + (rng.next() % 2) as usize;
    let waves: Vec<Wave> = (0..count)
        .map(|i| {
            let depth = i as f32 / (count - 1) as f32;
            Wave {
                base: 0.52 + 0.30 * depth + rng.range(-0.04, 0.04),
                amp: rng.range(0.06, 0.12),
                freq: rng.range(0.38, 0.85),
                phase: rng.range(0.0, 1.0),
                freq2: rng.range(1.1, 1.9),
                phase2: rng.range(0.0, 1.0),
                body: mix(color(mood.wave_far), color(mood.wave_near), depth),
                opacity: 0.58 + 0.34 * depth,
            }
        })
        .collect();

    // Crêtes calculées une fois par colonne.
    let step = 1.0 / n as f32;
    let crests: Vec<f32> = (0..n)
        .flat_map(|x| {
            let u = (x as f32 + 0.5) * step;
            waves.iter().map(move |w| w.crest(u))
        })
        .collect();

    // Largeur d'un bord adouci : un pixel et demi.
    let soft = 1.5 * step;
    let mut pixels = Vec::with_capacity(n * n * 3);
    for y in 0..n {
        let v = (y as f32 + 0.5) * step;
        for x in 0..n {
            let u = (x as f32 + 0.5) * step;
            // Ciel : dégradé vertical et lueur claire en haut.
            let mut c = mix(sky_top, sky_bottom, v);
            let lit = (-(((u - glow_x) / 0.55).powi(2) + (v / 0.45).powi(2))).exp();
            c = mix(c, crest, 0.30 * lit);
            // Lune : halo, puis disque pâle et translucide au bord plus clair.
            let d = ((u - moon_x).powi(2) + (v - moon_y).powi(2)).sqrt();
            let halo = (-(d / (2.4 * moon_r)).powi(2)).exp();
            c = mix(c, moon, 0.20 * halo);
            let disc = smoothstep(moon_r + soft, moon_r - soft, d);
            let rim = smoothstep(0.55 * moon_r, moon_r, d);
            c = mix(c, moon, disc * (0.52 + 0.30 * rim));
            // Nappes : crête claire, fine, qui se fond dans la couleur de la nappe.
            for (i, w) in waves.iter().enumerate() {
                let below = v - crests.get(x * count + i).copied().unwrap_or(1.0);
                if below > -soft {
                    let cover = smoothstep(-soft, soft, below) * w.opacity;
                    let line = (-(below / 0.012).powi(2)).exp();
                    let sheen = 1.0 - smoothstep(0.0, 0.22, below);
                    let shade = mix(w.body, crest, 0.55 * line + 0.28 * sheen);
                    c = mix(c, shade, cover);
                }
            }
            pixels.extend(c.map(|x| x.round().clamp(0.0, 255.0) as u8));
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
        let a = render(42, 64, &ArtStyle::GLACE);
        let b = render(42, 64, &ArtStyle::GLACE);
        assert_eq!((a.width, a.height), (64, 64));
        assert_eq!(a.pixels.len(), 64 * 64 * 3);
        assert_eq!(a.pixels, b.pixels);
    }

    #[test]
    fn different_seeds_differ() {
        let a = render(1, 32, &ArtStyle::GLACE);
        let b = render(2, 32, &ArtStyle::GLACE);
        assert_ne!(a.pixels, b.pixels);
    }

    #[test]
    fn tiny_sizes_are_clamped() {
        let a = render(7, 0, &ArtStyle::GLACE);
        assert_eq!(a.pixels.len(), (a.width * a.height * 3) as usize);
        assert!(a.width >= 8);
    }

    #[test]
    fn seed_depends_on_title_and_artist() {
        // Bibliothèque vide : album inconnu, graine de la chaîne vide, sans plantage.
        let lib = Library::default();
        assert_eq!(seed_for(&lib, 0), seed_for(&lib, 3));
    }
}
