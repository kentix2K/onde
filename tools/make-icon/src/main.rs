//! Logo d'onde : un carré arrondi noir et une onde rose (un « paquet d'onde » dont
//! l'amplitude s'éteint aux deux bouts). Dessiné par calcul (champ de distance, anticrénelé),
//! sans dépendance graphique : le résultat est reproductible au pixel près.
//!
//! Sorties (dossier `crates/app-desktop/assets/`) :
//! - `logo-<taille>.png` (16 à 256 px) : fenêtre, barre latérale, README ;
//! - `onde.ico` : icône multi-tailles (PNG intégrés, format accepté depuis Windows Vista) ;
//! - `onde.res` : ressource Windows compilée, liée à l'exe par `build.rs` (pas besoin de `rc.exe`).
//!
//! - et, pour l'appli iPhone (`crates/app-mobile/`), le logo sphère : icônes d'app et image de
//!   l'écran de lancement ([`sphere`]).
//!
//! Usage : `cargo run -p make-icon -- <dossier de sortie>`

mod sphere;

use std::path::{Path, PathBuf};

const SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
const BG: [f32; 3] = [0.047, 0.047, 0.055]; // #0c0c0e
const PINK: [f32; 3] = [1.0, 0.361, 0.616]; // #ff5c9d

/// Points de la courbe (coordonnées normalisées 0..1).
fn wave_points() -> Vec<(f32, f32)> {
    let n = 400;
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let x = 0.19 + 0.62 * t;
            let envelope = (std::f32::consts::PI * t).sin().powf(1.4);
            let y = 0.5 - 0.22 * envelope * (2.0 * std::f32::consts::PI * 2.0 * (t - 0.5)).cos();
            (x, y)
        })
        .collect()
}

fn dist_to_polyline(p: (f32, f32), pts: &[(f32, f32)]) -> f32 {
    let mut best = f32::MAX;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (cx, cy) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
        best = best.min((cx * cx + cy * cy).sqrt());
    }
    best
}

/// Distance signée à un carré arrondi centré (négative à l'intérieur).
fn rounded_square(p: (f32, f32), half: f32, radius: f32) -> f32 {
    let qx = (p.0 - 0.5).abs() - (half - radius);
    let qy = (p.1 - 0.5).abs() - (half - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// `radius` : arrondi des coins.
fn render(size: u32, pts: &[(f32, f32)], radius: f32) -> Vec<u8> {
    let s = size as f32;
    let px = 1.0 / s; // un pixel en coordonnées normalisées
    // Aux petites tailles, on épaissit un peu le trait pour qu'il reste lisible.
    let stroke = if size <= 24 {
        0.11
    } else if size <= 48 {
        0.095
    } else {
        0.08
    };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            let d_bg = rounded_square(p, 0.5, radius);
            let a_bg = (0.5 - d_bg / px).clamp(0.0, 1.0);
            let d_wave = dist_to_polyline(p, pts) - stroke / 2.0;
            let a_wave = (0.5 - d_wave / px).clamp(0.0, 1.0);
            for i in 0..3 {
                let v = BG[i] * (1.0 - a_wave) + PINK[i] * a_wave;
                out.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            out.push((a_bg * 255.0).round() as u8);
        }
    }
    out
}

fn encode_png(size: u32, rgba: &[u8]) -> Result<Vec<u8>, png::EncodingError> {
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut buf, size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header()?;
        w.write_image_data(rgba)?;
    }
    Ok(buf)
}

fn le16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn le32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// Côté d'une image dans un répertoire d'icônes (0 signifie 256).
fn dim(size: u32) -> u8 {
    if size >= 256 { 0 } else { size as u8 }
}

/// Fichier `.ico` : ICONDIR + une entrée par taille, images PNG à la suite.
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut v = Vec::new();
    le16(&mut v, 0);
    le16(&mut v, 1);
    le16(&mut v, images.len() as u16);
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, data) in images {
        v.extend_from_slice(&[dim(*size), dim(*size), 0, 0]);
        le16(&mut v, 1);
        le16(&mut v, 32);
        le32(&mut v, data.len() as u32);
        le32(&mut v, offset);
        offset += data.len() as u32;
    }
    for (_, data) in images {
        v.extend_from_slice(data);
    }
    v
}

/// Une entrée d'un fichier `.res` (format binaire des ressources Win32 compilées) avec un
/// type et un nom numériques.
fn res_entry(v: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    le32(v, data.len() as u32);
    le32(v, 32); // taille de l'en-tête : 8 + type (4) + nom (4) + 16
    le16(v, 0xFFFF);
    le16(v, kind);
    le16(v, 0xFFFF);
    le16(v, name);
    le32(v, 0); // DataVersion
    le16(v, flags);
    le16(v, if kind == 0 { 0 } else { 0x0409 }); // langue : anglais (États-Unis)
    le32(v, 0); // Version
    le32(v, 0); // Characteristics
    v.extend_from_slice(data);
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

/// Ressource Windows : une icône par taille (RT_ICON) + le groupe (RT_GROUP_ICON n° 1),
/// que l'Explorateur utilise comme icône de l'exe.
fn res(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let mut v = Vec::new();
    // Entrée nulle obligatoire en tête de fichier (type 0, nom 0, aucune donnée).
    res_entry(&mut v, 0, 0, 0, &[]);
    for (i, (_, data)) in images.iter().enumerate() {
        res_entry(&mut v, RT_ICON, (i + 1) as u16, 0x1010, data);
    }
    let mut group = Vec::new();
    le16(&mut group, 0);
    le16(&mut group, 1);
    le16(&mut group, images.len() as u16);
    for (i, (size, data)) in images.iter().enumerate() {
        group.extend_from_slice(&[dim(*size), dim(*size), 0, 0]);
        le16(&mut group, 1);
        le16(&mut group, 32);
        le32(&mut group, data.len() as u32);
        le16(&mut group, (i + 1) as u16);
    }
    res_entry(&mut v, RT_GROUP_ICON, 1, 0x1030, &group);
    v
}

fn run(out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out)?;
    let pts = wave_points();
    let mut images = Vec::new();
    for size in SIZES {
        let png = encode_png(size, &render(size, &pts, 0.22))?;
        std::fs::write(out.join(format!("logo-{size}.png")), &png)?;
        images.push((size, png));
    }
    // L'icône de l'exe ne garde que les tailles utilisées par Windows.
    let ico_set: Vec<(u32, Vec<u8>)> = images
        .iter()
        .filter(|(s, _)| [16, 24, 32, 48, 256].contains(s))
        .cloned()
        .collect();
    std::fs::write(out.join("onde.ico"), ico(&ico_set))?;
    std::fs::write(out.join("onde.res"), res(&ico_set))?;
    // Appli iPhone : son propre logo (la sphère). Icônes carrées et opaques (le système
    // applique son propre arrondi), et l'image de l'écran de lancement.
    let mobile = out.join("../../app-mobile");
    std::fs::create_dir_all(mobile.join("ios"))?;
    std::fs::create_dir_all(mobile.join("ui/assets"))?;
    for (size, name) in [(120, "AppIcon60x60@2x.png"), (180, "AppIcon60x60@3x.png")] {
        let png = encode_png(size, &sphere::render(size, 0.78, Some([5.0; 3])))?;
        std::fs::write(mobile.join("ios").join(name), png)?;
    }
    let png = encode_png(640, &sphere::render(640, 0.985, None))?;
    std::fs::write(mobile.join("ui/assets/logo-sphere.png"), png)?;
    println!("logo écrit dans {}", out.display());
    Ok(())
}

fn main() {
    let out = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("crates/app-desktop/assets"), PathBuf::from);
    if let Err(e) = run(&out) {
        eprintln!("erreur : {e}");
        std::process::exit(1);
    }
}
