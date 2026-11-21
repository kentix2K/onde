//! `gen-test-library` : fabrique une bibliothèque de test réaliste, sans jamais toucher aux
//! fichiers d'origine (ils sont seulement **lus** puis copiés).
//!
//! Deux étapes :
//! 1. `sources` : crée quelques clips courts (WAV + FLAC en pur Rust ; MP3/OGG/M4A/ALAC/AIFF/Opus
//!    via ffmpeg s'il est installé — outil de dev uniquement) et copie quelques vrais fichiers
//!    (par ex. le dossier eSound) ;
//! 2. `build` : duplique ces sources en N morceaux uniques (artistes, albums, disques, années,
//!    genres, pochettes intégrées ou `cover.jpg`/`folder.jpg`), réécrit les tags avec `lofty`,
//!    ajoute quelques fichiers corrompus, et écrit `manifest.tsv` (les tags attendus).
//!
//! Tout est déterministe (graine fixe) : même commande → même bibliothèque.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};

type Res<T> = Result<T, String>;

const USAGE: &str = "\
usage :
  gen-test-library sources --out <dossier> [--esound <dossier> --esound-count N] [--ffmpeg <ffmpeg.exe>]
  gen-test-library build --sources <dossier> --out <dossier> [--count 10000] [--seed 42]
                         [--corrupt 20] [--threads 8] [--force]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("sources") => cmd_sources(&args[1..]),
        Some("build") => cmd_build(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    if let Err(e) = res {
        eprintln!("gen-test-library : {e}");
        std::process::exit(1);
    }
}

/// Lecture minimaliste des options `--cle valeur` / `--drapeau`.
struct Opts(Vec<String>);

impl Opts {
    fn get(&self, key: &str) -> Option<&str> {
        let i = self.0.iter().position(|a| a == key)?;
        self.0.get(i + 1).map(String::as_str)
    }
    fn flag(&self, key: &str) -> bool {
        self.0.iter().any(|a| a == key)
    }
    fn num(&self, key: &str, default: usize) -> Res<usize> {
        self.get(key).map_or(Ok(default), |v| {
            v.parse().map_err(|e| format!("{key} : {e}"))
        })
    }
    fn path(&self, key: &str) -> Res<PathBuf> {
        self.get(key)
            .map(PathBuf::from)
            .ok_or_else(|| format!("option {key} obligatoire\n{USAGE}"))
    }
}

// ---------------------------------------------------------------------------------------------
// Aléatoire déterministe (xorshift64*) : pas besoin de la crate `rand` pour un outil de test.
// ---------------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below(hi - lo + 1)
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

// ---------------------------------------------------------------------------------------------
// Étape 1 : sources
// ---------------------------------------------------------------------------------------------

const SAMPLE_RATE: u32 = 44_100;
const CLIP_SECS: f32 = 4.0;
const N_CLIPS: usize = 4;

/// Signal stéréo 16 bits : un accord de trois sinusoïdes avec fondu, différent par clip.
fn clip_samples(k: usize) -> Vec<i16> {
    let base = [220.0f32, 261.63, 293.66, 329.63][k % 4];
    let n = (SAMPLE_RATE as f32 * CLIP_SECS) as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let fade = (t / 0.05).min(1.0) * ((CLIP_SECS - t) / 0.05).min(1.0);
        let s = (std::f32::consts::TAU * base * t).sin()
            + 0.6 * (std::f32::consts::TAU * base * 1.25 * t).sin()
            + 0.4 * (std::f32::consts::TAU * base * 1.5 * t).sin();
        let l = (s / 2.0 * fade * 0.5 * i16::MAX as f32) as i16;
        let r = (s / 2.0 * fade * 0.45 * i16::MAX as f32) as i16;
        out.push(l);
        out.push(r);
    }
    out
}

fn write_wav(path: &Path, samples: &[i16]) -> Res<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{path:?} : {e}"))?;
    for &s in samples {
        w.write_sample(s).map_err(|e| format!("{path:?} : {e}"))?;
    }
    w.finalize().map_err(|e| format!("{path:?} : {e}"))
}

fn write_flac(path: &Path, samples: &[i16]) -> Res<()> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let pcm: Vec<i32> = samples.iter().map(|&s| i32::from(s)).collect();
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| format!("config FLAC : {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(&pcm, 2, 16, SAMPLE_RATE as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("encodage FLAC : {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| format!("écriture FLAC : {e:?}"))?;
    let mut bytes = sink.as_slice().to_vec();
    // flacenc 0.5.1 écrit dans STREAMINFO un « bloc minimal » qui inclut le dernier bloc
    // (plus court), alors que la spécification FLAC l'exclut. symphonia en déduit à tort un
    // flux à taille de blocs variable et refuse le fichier. Les blocs étant ici de taille fixe,
    // la valeur conforme est min = max (octets 8-9 = min, 10-11 = max, après « fLaC » + en-tête).
    if bytes.len() > 12 && &bytes[0..4] == b"fLaC" {
        let (lo, hi) = bytes.split_at_mut(10);
        lo[8..10].copy_from_slice(&hi[0..2]);
    }
    std::fs::write(path, bytes).map_err(|e| format!("{path:?} : {e}"))
}

/// ffmpeg : dans le PATH, ou dans le dossier de liens de winget.
fn find_ffmpeg(opt: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = opt {
        return Some(PathBuf::from(p));
    }
    if Command::new("ffmpeg").arg("-version").output().is_ok() {
        return Some(PathBuf::from("ffmpeg"));
    }
    let links = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("Microsoft/WinGet/Links/ffmpeg.exe"))?;
    links.exists().then_some(links)
}

fn cmd_sources(args: &[String]) -> Res<()> {
    let o = Opts(args.to_vec());
    let out = o.path("--out")?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{out:?} : {e}"))?;

    for k in 0..N_CLIPS {
        let s = clip_samples(k);
        write_wav(&out.join(format!("clip{k}.wav")), &s)?;
        write_flac(&out.join(format!("clip{k}.flac")), &s)?;
    }
    println!("{N_CLIPS} clips WAV + FLAC générés (pur Rust)");

    match find_ffmpeg(o.get("--ffmpeg")) {
        None => println!("ffmpeg introuvable : pas de MP3/OGG/M4A/ALAC/AIFF/Opus synthétiques"),
        Some(ff) => {
            let targets: &[(&str, &[&str])] = &[
                ("mp3", &["-c:a", "libmp3lame", "-b:a", "192k"]),
                ("ogg", &["-c:a", "libvorbis", "-q:a", "4"]),
                ("m4a", &["-c:a", "aac", "-b:a", "160k"]),
                ("alac.m4a", &["-c:a", "alac"]),
                ("aiff", &["-c:a", "pcm_s16be"]),
                ("opus", &["-c:a", "libopus", "-b:a", "96k"]),
            ];
            for k in 0..N_CLIPS {
                let wav = out.join(format!("clip{k}.wav"));
                for (ext, codec) in targets {
                    let dst = out.join(format!("clip{k}.{ext}"));
                    let st = Command::new(&ff)
                        .args(["-y", "-loglevel", "error", "-i"])
                        .arg(&wav)
                        .args(*codec)
                        .arg(&dst)
                        .status()
                        .map_err(|e| format!("ffmpeg : {e}"))?;
                    if !st.success() {
                        println!("ffmpeg a échoué pour {dst:?} (ignoré)");
                    }
                }
            }
            println!("clips transcodés avec ffmpeg ({ff:?})");
        }
    }

    // Copie (lecture seule côté source) de quelques vrais fichiers, par ordre de nom.
    if let Some(dir) = o.get("--esound") {
        let n = o.num("--esound-count", 40)?;
        let mut files: Vec<(PathBuf, u64)> = std::fs::read_dir(dir)
            .map_err(|e| format!("{dir} : {e}"))?
            .filter_map(Result::ok)
            .filter_map(|e| Some((e.path(), e.metadata().ok()?.len())))
            .filter(|(_, len)| *len > 0 && *len <= 6 * 1024 * 1024)
            .collect();
        files.sort();
        for (i, (p, _)) in files.iter().take(n).enumerate() {
            let dst = out.join(format!("real{i:03}.m4a"));
            std::fs::copy(p, &dst).map_err(|e| format!("copie de {p:?} : {e}"))?;
        }
        println!("{} vrais fichiers copiés depuis {dir}", files.len().min(n));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Étape 2 : build
// ---------------------------------------------------------------------------------------------

/// Familles de formats et leur poids dans la bibliothèque (part approximative en %).
const FORMATS: &[(&str, usize)] = &[
    ("mp3", 30),
    ("flac", 25),
    ("m4a", 15),
    ("ogg", 8),
    ("alac", 5),
    ("wav", 5),
    ("aiff", 4),
    ("opus", 3),
    ("real", 5),
];

fn format_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    Some(if name.starts_with("real") {
        "real"
    } else if name.ends_with(".alac.m4a") {
        "alac"
    } else if name.ends_with(".mp3") {
        "mp3"
    } else if name.ends_with(".flac") {
        "flac"
    } else if name.ends_with(".m4a") {
        "m4a"
    } else if name.ends_with(".ogg") {
        "ogg"
    } else if name.ends_with(".wav") {
        "wav"
    } else if name.ends_with(".aiff") {
        "aiff"
    } else if name.ends_with(".opus") {
        "opus"
    } else {
        return None;
    })
}

/// Extension du fichier produit (les vrais fichiers eSound sont des MP4 audio → `.m4a`).
fn ext_of(path: &Path) -> String {
    path.extension()
        .map_or(String::new(), |e| e.to_string_lossy().to_lowercase())
}

const WORDS: &[&str] = &[
    "Midnight", "Echo", "Silver", "River", "Neon", "Ghost", "Velvet", "Thunder", "Paper", "Ocean",
    "Crystal", "Shadow", "Golden", "Electric", "Winter", "Summer", "Broken", "Wild", "Hollow",
    "Amber", "Northern", "Lights", "Heart", "Dream", "Fire", "Rain", "City", "Road", "Sky", "Star",
    "Mirror", "Garden", "Signal", "Static", "Horizon", "Desert", "Orbit", "Pulse", "Cascade",
    "Lumière", "Été", "Rêve", "Café", "Mélodie", "Nuit", "Ville", "Étoile", "Océan", "Forêt",
    "Sommeil", "Ruisseau", "Brume",
];
/// Quelques écritures non latines, pour tester plus tard le rendu des polices.
const EXOTIC: &[&str] = &[
    "東京",
    "夜明け",
    "Москва",
    "Ночь",
    "Αθήνα",
    "서울",
    "Sí",
    "Ñandú",
];
const GENRES: &[&str] = &[
    "Rock",
    "Pop",
    "Jazz",
    "Électro",
    "Hip-Hop",
    "Classique",
    "Folk",
    "Métal",
    "Soul",
    "Reggae",
    "Ambient",
    "Blues",
    "Funk",
    "Chanson française",
    "Techno",
    "Indie",
];

fn phrase(rng: &mut Rng, min: usize, max: usize) -> String {
    let n = rng.range(min, max);
    let mut s = String::new();
    for i in 0..n {
        if i > 0 {
            s.push(' ');
        }
        let w = if rng.chance(3) {
            rng.pick(EXOTIC)
        } else {
            rng.pick(WORDS)
        };
        s.push_str(w);
    }
    s
}

/// Rend un nom utilisable comme nom de fichier Windows ET Linux.
fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if "<>:\"/\\|?*".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() { "_".into() } else { out }
}

#[derive(Clone, Copy, PartialEq)]
enum CoverMode {
    Embedded,
    CoverJpg,
    FolderJpg,
    None,
}

impl CoverMode {
    fn label(self) -> &'static str {
        match self {
            CoverMode::Embedded => "embedded",
            CoverMode::CoverJpg => "cover.jpg",
            CoverMode::FolderJpg => "folder.jpg",
            CoverMode::None => "none",
        }
    }
}

struct Album {
    dir: PathBuf,
    title: String,
    album_artist: String,
    year: u16,
    genre: &'static str,
    cover: CoverMode,
    cover_jpeg: Option<Vec<u8>>,
    discs: u32,
}

struct Job {
    album: usize,
    source: PathBuf,
    dest: PathBuf,
    title: String,
    artist: String,
    disc: u32,
    track: u32,
    track_total: u32,
}

/// Pochette 500×500 : un dégradé dont les couleurs dépendent de l'album (≈ 20-40 Ko en JPEG).
fn make_cover(rng: &mut Rng) -> Res<Vec<u8>> {
    const S: usize = 500;
    let c1 = [
        rng.below(256) as f32,
        rng.below(256) as f32,
        rng.below(256) as f32,
    ];
    let c2 = [
        rng.below(256) as f32,
        rng.below(256) as f32,
        rng.below(256) as f32,
    ];
    let mut px = Vec::with_capacity(S * S * 3);
    for y in 0..S {
        for x in 0..S {
            let t = (x + y) as f32 / (2 * S) as f32;
            let ring = (((x as f32 - 250.0).hypot(y as f32 - 250.0) / 18.0).sin() * 18.0).max(0.0);
            for c in 0..3 {
                px.push((c1[c] * (1.0 - t) + c2[c] * t + ring).min(255.0) as u8);
            }
        }
    }
    let mut buf = Vec::new();
    jpeg_encoder::Encoder::new(&mut buf, 85)
        .encode(&px, S as u16, S as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("JPEG : {e}"))?;
    Ok(buf)
}

fn cmd_build(args: &[String]) -> Res<()> {
    let o = Opts(args.to_vec());
    let sources_dir = o.path("--sources")?;
    let out = o.path("--out")?;
    let count = o.num("--count", 10_000)?;
    let seed = o.num("--seed", 42)? as u64;
    let corrupt = o.num("--corrupt", 20)?;
    let threads = o.num("--threads", 8)?.max(1);

    // Garde-fous : on n'écrit que dans un dossier neuf (ou vidé explicitement avec --force).
    let src_abs = sources_dir
        .canonicalize()
        .map_err(|e| format!("{sources_dir:?} : {e}"))?;
    if out.exists() {
        let out_abs = out.canonicalize().map_err(|e| format!("{out:?} : {e}"))?;
        if out_abs.starts_with(&src_abs) || src_abs.starts_with(&out_abs) {
            return Err("--out ne doit ni contenir ni être dans --sources".into());
        }
        let non_empty = std::fs::read_dir(&out)
            .map_err(|e| e.to_string())?
            .next()
            .is_some();
        if non_empty && !o.flag("--force") {
            return Err(format!(
                "{out:?} n'est pas vide (ajouter --force pour le remplacer)"
            ));
        }
        if non_empty {
            std::fs::remove_dir_all(&out).map_err(|e| format!("nettoyage de {out:?} : {e}"))?;
        }
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("{out:?} : {e}"))?;

    // Sources disponibles par famille de format.
    let mut by_format: Vec<(&'static str, usize, Vec<PathBuf>)> =
        FORMATS.iter().map(|&(f, w)| (f, w, Vec::new())).collect();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&sources_dir)
        .map_err(|e| format!("{sources_dir:?} : {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for p in entries {
        if let Some(f) = format_of(&p)
            && let Some(slot) = by_format.iter_mut().find(|(name, _, _)| *name == f)
        {
            slot.2.push(p);
        }
    }
    by_format.retain(|(_, _, v)| !v.is_empty());
    if by_format.is_empty() {
        return Err("aucune source audio trouvée (lancer d'abord la commande `sources`)".into());
    }
    let total_w: usize = by_format.iter().map(|(_, w, _)| w).sum();

    // Plan déterministe : artistes → albums → pistes.
    let mut rng = Rng::new(seed);
    let n_artists = (count / 40).max(1);
    // Noms d'artistes uniques (un suffixe numérique départage les doublons).
    let mut seen_artists = std::collections::HashSet::new();
    let artists: Vec<String> = (0..n_artists)
        .map(|i| {
            let mut a = phrase(&mut rng, 1, 3);
            if rng.chance(20) {
                a = format!("The {a}");
            }
            if !seen_artists.insert(a.clone()) {
                a = format!("{a} {i}");
                seen_artists.insert(a.clone());
            }
            a
        })
        .collect();

    let mut albums: Vec<Album> = Vec::new();
    let mut jobs: Vec<Job> = Vec::with_capacity(count);
    let mut album_names = std::collections::HashSet::new();
    while jobs.len() < count {
        let compilation = rng.chance(5);
        let album_artist = if compilation {
            "Various Artists".to_string()
        } else {
            rng.pick(&artists).clone()
        };
        let mut title = phrase(&mut rng, 1, 4);
        while !album_names.insert((album_artist.clone(), title.clone())) {
            title.push_str(" II");
        }
        let year = rng.range(1960, 2026) as u16;
        let discs = if rng.chance(8) { 2 } else { 1 };
        let per_disc = rng.range(6, 14);
        let cover = match rng.below(100) {
            0..40 => CoverMode::Embedded,
            40..65 => CoverMode::CoverJpg,
            65..80 => CoverMode::FolderJpg,
            _ => CoverMode::None,
        };
        let cover_jpeg = if cover == CoverMode::None {
            None
        } else {
            Some(make_cover(&mut rng)?)
        };
        // Un album = un seul format, comme dans la vraie vie.
        let mut pick = rng.below(total_w);
        let fmt_idx = by_format
            .iter()
            .position(|(_, w, _)| {
                if pick < *w {
                    true
                } else {
                    pick -= w;
                    false
                }
            })
            .unwrap_or(0);
        let dir = out
            .join(sanitize(&album_artist))
            .join(sanitize(&format!("{year} - {title}")));
        let a_idx = albums.len();
        albums.push(Album {
            dir: dir.clone(),
            title,
            album_artist: album_artist.clone(),
            year,
            genre: rng.pick(GENRES),
            cover,
            cover_jpeg,
            discs,
        });
        for disc in 1..=discs {
            for track in 1..=per_disc as u32 {
                if jobs.len() >= count {
                    break;
                }
                let sources = &by_format[fmt_idx].2;
                let source = rng.pick(sources).clone();
                let title = phrase(&mut rng, 1, 5);
                let artist = if compilation {
                    rng.pick(&artists).clone()
                } else {
                    album_artist.clone()
                };
                let sub = if discs > 1 {
                    dir.join(format!("CD {disc}"))
                } else {
                    dir.clone()
                };
                let ext = if by_format[fmt_idx].0 == "real" {
                    "m4a".to_string()
                } else {
                    ext_of(&source)
                };
                let dest = sub.join(format!("{track:02} - {}.{ext}", sanitize(&title)));
                jobs.push(Job {
                    album: a_idx,
                    source,
                    dest,
                    title,
                    artist,
                    disc,
                    track,
                    track_total: per_disc as u32,
                });
            }
        }
    }

    // Dossiers + pochettes « fichier » (cover.jpg / folder.jpg).
    for a in &albums {
        std::fs::create_dir_all(&a.dir).map_err(|e| format!("{:?} : {e}", a.dir))?;
        for disc in 1..=a.discs {
            if a.discs > 1 {
                let d = a.dir.join(format!("CD {disc}"));
                std::fs::create_dir_all(&d).map_err(|e| format!("{d:?} : {e}"))?;
            }
        }
        let name = match a.cover {
            CoverMode::CoverJpg => Some("cover.jpg"),
            CoverMode::FolderJpg => Some("folder.jpg"),
            _ => None,
        };
        if let (Some(name), Some(jpeg)) = (name, &a.cover_jpeg) {
            std::fs::write(a.dir.join(name), jpeg).map_err(|e| format!("pochette : {e}"))?;
        }
    }

    // Copie + écriture des tags, en parallèle (threads simples, pas de runtime).
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::<String>::new());
    let tagged_ok: Vec<AtomicUsize> = (0..jobs.len()).map(|_| AtomicUsize::new(0)).collect();
    let started = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    match write_track(job, &albums[job.album]) {
                        Ok(()) => tagged_ok[i].store(1, Ordering::Relaxed),
                        Err(e) => {
                            if let Ok(mut f) = failures.lock() {
                                f.push(format!("{:?} : {e}", job.dest));
                            }
                        }
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap_or_default();

    // Fichiers volontairement corrompus (doivent être ignorés sans crash par l'appli).
    let bad_dir = out.join("_corrompus");
    if corrupt > 0 {
        std::fs::create_dir_all(&bad_dir).map_err(|e| format!("{bad_dir:?} : {e}"))?;
        let any_flac = by_format
            .iter()
            .find(|(f, _, _)| *f == "flac")
            .and_then(|(_, _, v)| v.first());
        for i in 0..corrupt {
            let p = bad_dir.join(match i % 3 {
                0 => format!("vide {i}.mp3"),
                1 => format!("tronque {i}.flac"),
                _ => format!("pas de l'audio {i}.ogg"),
            });
            let data: Vec<u8> = match (i % 3, any_flac) {
                (0, _) => Vec::new(),
                (1, Some(f)) => std::fs::read(f)
                    .map(|d| d[..d.len().min(4096)].to_vec())
                    .unwrap_or_default(),
                _ => b"ceci n'est pas un fichier audio".to_vec(),
            };
            std::fs::write(&p, data).map_err(|e| format!("{p:?} : {e}"))?;
        }
    }

    // Manifeste : les métadonnées attendues, pour vérifier le scanner en phase 2.
    let mut tsv = String::from(
        "path\ttitle\tartist\talbum_artist\talbum\tdisc\ttrack\ttrack_total\tyear\tgenre\tcover\ttags_written\n",
    );
    for (i, j) in jobs.iter().enumerate() {
        let a = &albums[j.album];
        let rel = j
            .dest
            .strip_prefix(&out)
            .unwrap_or(&j.dest)
            .to_string_lossy()
            .replace('\\', "/");
        let _ = writeln!(
            tsv,
            "{rel}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            j.title,
            j.artist,
            a.album_artist,
            a.title,
            j.disc,
            j.track,
            j.track_total,
            a.year,
            a.genre,
            a.cover.label(),
            tagged_ok[i].load(Ordering::Relaxed)
        );
    }
    std::fs::write(out.join("manifest.tsv"), tsv).map_err(|e| format!("manifeste : {e}"))?;

    let secs = started.elapsed().as_secs_f64();
    println!(
        "{} morceaux, {} albums, {} artistes en {:.1} s ({:.0} fichiers/s) ; {} corrompus volontaires",
        jobs.len(),
        albums.len(),
        n_artists,
        secs,
        jobs.len() as f64 / secs.max(1e-9),
        corrupt
    );
    for (f, _, v) in &by_format {
        let n = jobs.iter().filter(|j| v.contains(&j.source)).count();
        println!("  {f:<5} {n:>6} morceaux ({} sources)", v.len());
    }
    if !failures.is_empty() {
        println!(
            "{} fichiers copiés mais SANS tags (écriture refusée) — ex. : {}",
            failures.len(),
            failures.first().map_or("", String::as_str)
        );
    }
    Ok(())
}

fn write_track(job: &Job, album: &Album) -> Res<()> {
    std::fs::copy(&job.source, &job.dest).map_err(|e| format!("copie : {e}"))?;
    let file_type = Probe::open(&job.dest)
        .and_then(|p| p.guess_file_type().map_err(Into::into))
        .map_err(|e| format!("détection : {e}"))?
        .file_type()
        .ok_or("type de fichier inconnu")?;
    let mut tag = Tag::new(file_type.primary_tag_type());
    tag.set_title(job.title.clone());
    tag.set_artist(job.artist.clone());
    tag.set_album(album.title.clone());
    tag.insert_text(ItemKey::AlbumArtist, album.album_artist.clone());
    tag.set_track(job.track);
    tag.set_track_total(job.track_total);
    tag.set_disk(job.disc);
    tag.set_disk_total(album.discs);
    tag.set_date(lofty::tag::items::Timestamp {
        year: album.year,
        ..Default::default()
    });
    tag.set_genre(album.genre.to_string());
    if album.cover == CoverMode::Embedded
        && let Some(jpeg) = &album.cover_jpeg
    {
        tag.push_picture(
            Picture::unchecked(jpeg.clone())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Jpeg)
                .build(),
        );
    }
    tag.save_to_path(&job.dest, WriteOptions::default())
        .map_err(|e| format!("tags : {e}"))
}
