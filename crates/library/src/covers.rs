//! Pochettes : miniatures générées en arrière-plan, cache disque, cache mémoire plafonné.
//!
//! - On ne garde **jamais** une pochette en pleine résolution en mémoire : la source (image
//!   intégrée ou `cover.jpg`) est décodée, réduite en 64 px et 256 px, réencodée en JPEG dans
//!   le cache disque, puis libérée.
//! - Le cache mémoire ([`CoverCache`]) ne contient que des miniatures décodées (RGB), et il est
//!   plafonné **en octets** : au-delà, les moins récemment utilisées sont évincées.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::LibraryError;
use crate::index::Library;
use crate::model::{AlbumId, NONE};

/// Tailles de miniatures (côté, en pixels) : listes et grille / lecteur.
pub const SIZES: [u32; 2] = [64, 256];

/// D'où vient la pochette d'un album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverSource {
    /// Image intégrée au fichier audio.
    Embedded(PathBuf),
    /// Fichier image du dossier (`cover.jpg`, `folder.png`...).
    File(PathBuf),
}

impl CoverSource {
    pub fn path(&self) -> &Path {
        match self {
            CoverSource::Embedded(p) | CoverSource::File(p) => p,
        }
    }
}

/// Source de la pochette d'un album : le fichier du dossier en priorité (souvent de meilleure
/// qualité), sinon l'image intégrée au premier morceau qui en a une.
pub fn cover_source(lib: &Library, album: AlbumId) -> Option<CoverSource> {
    let a = lib.album(album)?;
    if a.cover_folder != NONE {
        return Some(CoverSource::File(
            Path::new(lib.folder_path(a.cover_folder)).join(lib.str(a.cover_file)),
        ));
    }
    if a.cover_track != NONE {
        return lib.path(a.cover_track).map(CoverSource::Embedded);
    }
    None
}

/// Empreinte stable (FNV-1a 64 bits) : identique d'une exécution et d'une version de Rust à
/// l'autre, contrairement au hachage par défaut de la bibliothèque standard.
fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for &b in *p {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Partie d'un chemin qui identifie la source. Sur iPhone, le dossier de l'app change de nom
/// (`.../Containers/Data/Application/<identifiant>/`) à chaque mise à jour : on n'en tient pas
/// compte, sinon toutes les miniatures seraient refaites à chaque fois. Ailleurs : le chemin
/// entier.
fn stable_path(path: &str) -> &str {
    path.split_once("/Containers/Data/Application/")
        .and_then(|(_, rest)| rest.split_once('/'))
        .map_or(path, |(_, inside)| inside)
}

/// Clé de cache : chemin de la source + sa taille + sa date. Une pochette remplacée sur le
/// disque change de clé, donc la miniature est régénérée.
pub fn cache_key(source: &CoverSource) -> u64 {
    let path = source.path();
    let (size, mtime) = std::fs::metadata(path)
        .map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            (m.len(), t)
        })
        .unwrap_or((0, 0));
    let kind: &[u8] = if matches!(source, CoverSource::Embedded(_)) {
        b"e"
    } else {
        b"f"
    };
    fnv1a(&[
        kind,
        stable_path(&path.to_string_lossy()).as_bytes(),
        &size.to_le_bytes(),
        &mtime.to_le_bytes(),
    ])
}

pub fn thumb_path(cache_dir: &Path, key: u64, size: u32) -> PathBuf {
    cache_dir.join(format!("{key:016x}_{size}.jpg"))
}

/// Image RGB 8 bits.
#[derive(Debug, Clone)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Décode une image JPEG ou PNG en RGB.
pub fn decode_rgb(bytes: &[u8]) -> Result<Rgb, LibraryError> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return decode_png(bytes);
    }
    let mut dec = zune_jpeg::JpegDecoder::new(Cursor::new(bytes));
    let raw = dec
        .decode()
        .map_err(|e| LibraryError::Image(format!("{e:?}")))?;
    let info = dec
        .info()
        .ok_or_else(|| LibraryError::Image("JPEG sans en-tête".into()))?;
    let comps = dec.output_colorspace().map_or(3, |c| c.num_components());
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    Ok(Rgb {
        width: w,
        height: h,
        pixels: to_rgb(raw, comps),
    })
}

fn decode_png(bytes: &[u8]) -> Result<Rgb, LibraryError> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec
        .read_info()
        .map_err(|e| LibraryError::Image(e.to_string()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| LibraryError::Image("PNG trop grand".into()))?;
    let mut buf = vec![0u8; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| LibraryError::Image(e.to_string()))?;
    buf.truncate(info.buffer_size());
    let comps = info.color_type.samples();
    Ok(Rgb {
        width: info.width,
        height: info.height,
        pixels: to_rgb(buf, comps),
    })
}

/// Ramène 1 (gris), 2 (gris + alpha), 3 (RGB) ou 4 (RGBA) composantes à du RGB.
fn to_rgb(raw: Vec<u8>, comps: usize) -> Vec<u8> {
    match comps {
        3 => raw,
        1 => raw.iter().flat_map(|&g| [g, g, g]).collect(),
        2 => raw
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0]])
            .collect(),
        4 => raw
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        _ => raw,
    }
}

/// Réduit une image en carré `size`×`size` (recadrage centré, filtre de qualité).
pub fn square_thumbnail(img: &Rgb, size: u32) -> Result<Rgb, LibraryError> {
    use fast_image_resize::images::Image;
    use fast_image_resize::{PixelType, ResizeOptions, Resizer};
    let src = Image::from_vec_u8(img.width, img.height, img.pixels.clone(), PixelType::U8x3)
        .map_err(|e| LibraryError::Image(e.to_string()))?;
    let mut dst = Image::new(size, size, PixelType::U8x3);
    Resizer::new()
        .resize(
            &src,
            &mut dst,
            &ResizeOptions::new().fit_into_destination(Some((0.5, 0.5))),
        )
        .map_err(|e| LibraryError::Image(e.to_string()))?;
    Ok(Rgb {
        width: size,
        height: size,
        pixels: dst.into_vec(),
    })
}

fn encode_jpeg(img: &Rgb, quality: u8) -> Result<Vec<u8>, LibraryError> {
    let mut out = Vec::new();
    let (w, h) = (u16::try_from(img.width), u16::try_from(img.height));
    let (Ok(w), Ok(h)) = (w, h) else {
        return Err(LibraryError::Image("image trop grande".into()));
    };
    jpeg_encoder::Encoder::new(&mut out, quality)
        .encode(&img.pixels, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| LibraryError::Image(e.to_string()))?;
    Ok(out)
}

/// Génère les miniatures d'une source si elles n'existent pas encore. Renvoie `true` si du
/// travail a été fait.
pub fn ensure_thumbnails(source: &CoverSource, cache_dir: &Path) -> Result<bool, LibraryError> {
    let key = cache_key(source);
    if SIZES
        .iter()
        .all(|&s| thumb_path(cache_dir, key, s).exists())
    {
        return Ok(false);
    }
    let bytes = match source {
        CoverSource::File(p) => std::fs::read(p).map_err(LibraryError::Io)?,
        CoverSource::Embedded(p) => crate::tags::read_embedded_cover(p)
            .ok_or_else(|| LibraryError::Image("pochette intégrée introuvable".into()))?,
    };
    let img = decode_rgb(&bytes)?;
    drop(bytes);
    std::fs::create_dir_all(cache_dir).map_err(LibraryError::Io)?;
    for &s in &SIZES {
        let thumb = square_thumbnail(&img, s)?;
        let jpeg = encode_jpeg(&thumb, 85)?;
        let path = thumb_path(cache_dir, key, s);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, jpeg).map_err(LibraryError::Io)?;
        std::fs::rename(&tmp, &path).map_err(LibraryError::Io)?;
    }
    Ok(true)
}

/// Côté des pochettes « grand format » (écran verrouillé du téléphone).
pub const LARGE: u32 = 600;

/// Produit (si elle n'existe pas déjà) la pochette carrée de `size` px d'une source et
/// renvoie son chemin dans le cache. Une source plus petite n'est pas agrandie au-delà de
/// ce que fait le redimensionnement : la qualité reste celle de l'original.
pub fn ensure_size(
    source: &CoverSource,
    cache_dir: &Path,
    size: u32,
) -> Result<PathBuf, LibraryError> {
    let path = thumb_path(cache_dir, cache_key(source), size);
    if path.exists() {
        return Ok(path);
    }
    let bytes = match source {
        CoverSource::File(p) => std::fs::read(p).map_err(LibraryError::Io)?,
        CoverSource::Embedded(p) => crate::tags::read_embedded_cover(p)
            .ok_or_else(|| LibraryError::Image("pochette intégrée introuvable".into()))?,
    };
    let img = decode_rgb(&bytes)?;
    drop(bytes);
    std::fs::create_dir_all(cache_dir).map_err(LibraryError::Io)?;
    let jpeg = encode_jpeg(&square_thumbnail(&img, size)?, 88)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, jpeg).map_err(LibraryError::Io)?;
    std::fs::rename(&tmp, &path).map_err(LibraryError::Io)?;
    Ok(path)
}

#[derive(Debug, Clone, Default)]
pub struct ThumbStats {
    pub albums_with_cover: usize,
    pub generated: usize,
    pub already_cached: usize,
    pub failed: usize,
    pub ms: f64,
}

/// Génère (en parallèle) les miniatures manquantes de tous les albums.
pub fn generate_all(
    lib: &Library,
    cache_dir: &Path,
    threads: usize,
    on_worker_start: Option<Arc<dyn Fn() + Send + Sync>>,
) -> ThumbStats {
    let t0 = Instant::now();
    let jobs: Vec<CoverSource> = (0..lib.album_count() as AlbumId)
        .filter_map(|a| cover_source(lib, a))
        .collect();
    let next = AtomicUsize::new(0);
    let generated = AtomicUsize::new(0);
    let cached = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let threads = threads.max(1).min(jobs.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                if let Some(f) = &on_worker_start {
                    f();
                }
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    match ensure_thumbnails(job, cache_dir) {
                        Ok(true) => generated.fetch_add(1, Ordering::Relaxed),
                        Ok(false) => cached.fetch_add(1, Ordering::Relaxed),
                        Err(_) => failed.fetch_add(1, Ordering::Relaxed),
                    };
                }
            });
        }
    });
    ThumbStats {
        albums_with_cover: jobs.len(),
        generated: generated.into_inner(),
        already_cached: cached.into_inner(),
        failed: failed.into_inner(),
        ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Retire du cache disque les miniatures qui ne correspondent plus à aucun album de l'index
/// (pochettes remplacées, albums partis). Seuls les fichiers nommés comme les nôtres
/// (`<16 chiffres hexadécimaux>_<taille>.jpg`) sont concernés. Renvoie le nombre de fichiers
/// retirés. Rien n'est fait si l'index n'a aucune pochette : il est peut-être incomplet.
pub fn prune(lib: &Library, cache_dir: &Path) -> usize {
    let keep: std::collections::HashSet<u64> = (0..lib.album_count() as AlbumId)
        .filter_map(|a| cover_source(lib, a))
        .map(|s| cache_key(&s))
        .collect();
    if keep.is_empty() {
        return 0;
    }
    let Ok(dir) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in dir.flatten() {
        let name = entry.file_name();
        let key = name
            .to_str()
            .and_then(|n| n.strip_suffix(".jpg"))
            .and_then(|n| n.split_once('_'))
            .filter(|(key, size)| key.len() == 16 && size.parse::<u32>().is_ok())
            .and_then(|(key, _)| u64::from_str_radix(key, 16).ok());
        if key.is_some_and(|k| !keep.contains(&k)) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Miniature décodée, partagée sans copie (`Arc` = compteur de références thread-safe).
pub type Thumb = Arc<Rgb>;

/// Cache mémoire de miniatures, plafonné en octets, éviction « moins récemment utilisée ».
pub struct CoverCache {
    cache_dir: PathBuf,
    cap_bytes: usize,
    used_bytes: usize,
    tick: u64,
    entries: HashMap<(AlbumId, u32), (Thumb, u64)>,
    /// Clé disque de chaque album (calculée une fois : un `stat` par source).
    keys: HashMap<AlbumId, Option<u64>>,
}

impl CoverCache {
    pub fn new(cache_dir: PathBuf, cap_bytes: usize) -> Self {
        CoverCache {
            cache_dir,
            cap_bytes,
            used_bytes: 0,
            tick: 0,
            entries: HashMap::new(),
            keys: HashMap::new(),
        }
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Vide tout (fenêtre réduite : on libère la mémoire).
    pub fn clear(&mut self) {
        self.entries = HashMap::new();
        self.keys = HashMap::new();
        self.used_bytes = 0;
    }

    /// Miniature d'un album (lecture disque + décodage si absente). À appeler hors du thread UI.
    pub fn get(&mut self, lib: &Library, album: AlbumId, size: u32) -> Option<Thumb> {
        self.tick += 1;
        if let Some((thumb, t)) = self.entries.get_mut(&(album, size)) {
            *t = self.tick;
            return Some(thumb.clone());
        }
        let key = (*self
            .keys
            .entry(album)
            .or_insert_with(|| cover_source(lib, album).map(|s| cache_key(&s))))?;
        let bytes = std::fs::read(thumb_path(&self.cache_dir, key, size)).ok()?;
        let img = Arc::new(decode_rgb(&bytes).ok()?);
        let cost = img.pixels.len();
        self.used_bytes += cost;
        self.entries.insert((album, size), (img.clone(), self.tick));
        while self.used_bytes > self.cap_bytes && self.entries.len() > 1 {
            let Some((&oldest, _)) = self.entries.iter().min_by_key(|(_, (_, t))| *t) else {
                break;
            };
            if let Some((evicted, _)) = self.entries.remove(&oldest) {
                self.used_bytes -= evicted.pixels.len();
            }
        }
        Some(img)
    }
}
