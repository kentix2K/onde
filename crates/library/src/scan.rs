//! Scan des dossiers : parcours, comparaison avec l'index précédent, lecture des tags en
//! parallèle pour les seuls fichiers nouveaux ou modifiés, reconstruction de l'index.
//!
//! Scan incrémental : un fichier dont `(chemin, taille, date de modification)` n'a pas changé
//! n'est **pas relu** ; ses métadonnées sont reprises de l'ancien index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::index::{Library, LibraryBuilder, TrackInput, TrackMeta, TrackMetaRef};
use crate::model::{TrackId, flags};
use crate::overlay::Overlay;
use crate::tags::read_meta;

/// Extensions audio prises en compte.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "mp4", "ogg", "oga", "opus", "wav", "aif", "aiff",
];
/// Noms de fichiers de pochette reconnus dans un dossier (sans tenir compte de la casse).
pub const COVER_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "album.jpg",
    "album.png",
];

/// Avancement du scan (envoyé régulièrement si un canal est fourni).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanProgress {
    /// Parcours des dossiers : fichiers audio trouvés jusqu'ici.
    Walking {
        found: usize,
    },
    /// Lecture des tags : `done` fichiers lus sur `total` à lire.
    Reading {
        done: usize,
        total: usize,
    },
    Building,
}

#[derive(Clone, Default)]
pub struct ScanOptions {
    /// Threads de lecture des tags (0 = automatique : min(cœurs, 8)).
    pub threads: usize,
    /// Appelé au démarrage de chaque thread de lecture (ex. : baisser sa priorité).
    pub on_worker_start: Option<Arc<dyn Fn() + Send + Sync>>,
    pub progress: Option<crossbeam_channel::Sender<ScanProgress>>,
    /// Métadonnées externes pour les fichiers sans tags (voir [`crate::overlay`]).
    pub overlay: Option<Arc<Overlay>>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanStats {
    pub files: usize,
    pub unchanged: usize,
    pub added: usize,
    pub modified: usize,
    pub removed: usize,
    /// Fichiers ignorés (illisibles), avec la raison.
    pub failed: Vec<(PathBuf, String)>,
    /// Doublons ignorés (voir `Overlay::hide`).
    pub hidden: usize,
    pub walk_ms: f64,
    pub tags_ms: f64,
    pub build_ms: f64,
    pub total_ms: f64,
}

struct Candidate {
    folder: String,
    name: String,
    size: u64,
    mtime_ns: i64,
}

enum Plan {
    Reuse(TrackId),
    /// À lire ; `Some(added_at)` si le fichier existait déjà (modifié).
    Read(Option<u32>),
}

fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

fn now_secs() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

fn has_ext(name: &str, list: &[&str]) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Remplace les métadonnées d'un fichier **sans titre dans ses tags** (ou déjà enrichi) par
/// celles de la source externe, si elle le connaît. Durée et format restent ceux du fichier.
fn with_overlay<'a>(
    meta: TrackMetaRef<'a>,
    overlay: Option<&'a Overlay>,
    path: Option<&Path>,
) -> (TrackMetaRef<'a>, Option<&'a Path>) {
    let eligible = meta.flags & (flags::TITLE_FROM_FILENAME | flags::EXTERNAL_META) != 0;
    let ext = match (overlay, path) {
        (Some(o), Some(p)) if eligible => o.get(p),
        _ => None,
    };
    match ext {
        Some(e) => (
            TrackMetaRef {
                title: &e.title,
                artist: &e.artist,
                album_artist: &e.album_artist,
                album: &e.album,
                genre: meta.genre,
                track_no: e.track_no,
                disc_no: meta.disc_no,
                year: e.year,
                duration_ms: meta.duration_ms,
                format: meta.format,
                flags: (meta.flags & !(flags::TITLE_FROM_FILENAME | flags::NO_TAGS))
                    | flags::EXTERNAL_META,
            },
            e.cover.as_deref(),
        ),
        None => (meta, None),
    }
}

/// (dossier, nom de fichier) d'une image de pochette externe.
fn cover_parts(cover: Option<&Path>) -> Option<(&str, &str)> {
    let c = cover?;
    Some((c.parent()?.to_str()?, c.file_name()?.to_str()?))
}

/// Scanne `roots` en réutilisant ce qui n'a pas changé dans `previous`.
pub fn scan(previous: &Library, roots: &[PathBuf], opts: &ScanOptions) -> (Library, ScanStats) {
    let t0 = Instant::now();
    let mut stats = ScanStats::default();

    // 1. Parcours des dossiers (les métadonnées viennent du listing : pas d'accès fichier).
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut covers: Vec<(String, String)> = Vec::new();
    for root in roots {
        for entry in walkdir::WalkDir::new(root).follow_links(false) {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let folder = entry
                .path()
                .parent()
                .map_or(String::new(), |p| p.to_string_lossy().into_owned());
            if has_ext(&name, AUDIO_EXTENSIONS) {
                let Ok(meta) = entry.metadata() else { continue };
                candidates.push(Candidate {
                    folder,
                    name,
                    size: meta.len(),
                    mtime_ns: mtime_ns(&meta),
                });
                if candidates.len().is_multiple_of(2048)
                    && let Some(tx) = &opts.progress
                {
                    let _ = tx.send(ScanProgress::Walking {
                        found: candidates.len(),
                    });
                }
            } else if COVER_NAMES.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                covers.push((folder, name));
            }
        }
    }
    // Doublons signalés par la source externe : pas indexés.
    if let Some(o) = opts.overlay.as_deref() {
        let before = candidates.len();
        candidates.retain(|c| !o.is_hidden(&Path::new(&c.folder).join(&c.name)));
        stats.hidden = before - candidates.len();
    }
    // Ordre stable (dossier puis nom) : même disque → même index.
    candidates.sort_unstable_by(|a, b| (&a.folder, &a.name).cmp(&(&b.folder, &b.name)));
    stats.files = candidates.len();
    stats.walk_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // 2. Comparaison avec l'ancien index : (dossier, nom) → morceau.
    let mut old: HashMap<(&str, &str), TrackId> = HashMap::with_capacity(previous.track_count());
    for (i, t) in previous.tracks().iter().enumerate() {
        old.insert(
            (previous.folder_path(t.folder), previous.str(t.file_name)),
            i as TrackId,
        );
    }
    let overlay = opts.overlay.as_deref();
    let plans: Vec<Plan> = candidates
        .iter()
        .map(|c| match old.get(&(c.folder.as_str(), c.name.as_str())) {
            Some(&id) => {
                let t = &previous.tracks()[id as usize];
                // Enrichi par une source externe qui ne le connaît plus : on relit le fichier.
                let orphan = t.flags & flags::EXTERNAL_META != 0
                    && overlay
                        .is_some_and(|o| o.get(&Path::new(&c.folder).join(&c.name)).is_none());
                if t.size == c.size && t.mtime_ns == c.mtime_ns && !orphan {
                    Plan::Reuse(id)
                } else {
                    Plan::Read(Some(t.added_at))
                }
            }
            None => Plan::Read(None),
        })
        .collect();
    let seen = plans
        .iter()
        .filter_map(|p| {
            if let Plan::Reuse(id) = p {
                Some(*id)
            } else {
                None
            }
        })
        .count()
        + plans
            .iter()
            .filter(|p| matches!(p, Plan::Read(Some(_))))
            .count();
    stats.removed = previous.track_count().saturating_sub(seen);

    // 3. Lecture des tags des fichiers à lire, en parallèle (threads simples, sans runtime).
    let t_tags = Instant::now();
    let to_read: Vec<usize> = plans
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p, Plan::Read(_)))
        .map(|(i, _)| i)
        .collect();
    let mut results: Vec<Option<Result<TrackMeta, String>>> =
        (0..candidates.len()).map(|_| None).collect();
    if !to_read.is_empty() {
        let threads = if opts.threads == 0 {
            std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(8)
        } else {
            opts.threads
        }
        .min(to_read.len());
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let total = to_read.len();
        let chunks: Vec<Vec<(usize, Result<TrackMeta, String>)>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        if let Some(f) = &opts.on_worker_start {
                            f();
                        }
                        let mut out = Vec::new();
                        loop {
                            let k = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&i) = to_read.get(k) else { break };
                            let c = &candidates[i];
                            let path = Path::new(&c.folder).join(&c.name);
                            out.push((i, read_meta(&path).map_err(|e| e.to_string())));
                            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                            if d.is_multiple_of(256)
                                && let Some(tx) = &opts.progress
                            {
                                let _ = tx.send(ScanProgress::Reading { done: d, total });
                            }
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for (i, r) in chunks.into_iter().flatten() {
            results[i] = Some(r);
        }
    }
    stats.tags_ms = t_tags.elapsed().as_secs_f64() * 1000.0;

    // 4. Reconstruction de l'index (dans l'ordre stable des fichiers).
    if let Some(tx) = &opts.progress {
        let _ = tx.send(ScanProgress::Building);
    }
    let t_build = Instant::now();
    let now = now_secs();
    let mut b = LibraryBuilder::with_capacity(candidates.len());
    for r in roots {
        b.add_root(&r.to_string_lossy());
    }
    for (folder, name) in &covers {
        b.folder_cover(folder, name);
    }
    for (i, c) in candidates.iter().enumerate() {
        match &plans[i] {
            Plan::Reuse(id) => {
                if let Some(meta) = previous.meta_ref(*id) {
                    let added_at = previous.tracks()[*id as usize].added_at;
                    let path = overlay.map(|_| Path::new(&c.folder).join(&c.name));
                    let (meta, cover) = with_overlay(meta, overlay, path.as_deref());
                    b.add_track(&TrackInput {
                        folder: &c.folder,
                        file_name: &c.name,
                        size: c.size,
                        mtime_ns: c.mtime_ns,
                        added_at,
                        meta,
                        cover: cover_parts(cover),
                    });
                    stats.unchanged += 1;
                }
            }
            Plan::Read(prev_added) => match results[i].take() {
                Some(Ok(meta)) => {
                    let path = overlay.map(|_| Path::new(&c.folder).join(&c.name));
                    let (meta, cover) = with_overlay(meta.as_ref(), overlay, path.as_deref());
                    b.add_track(&TrackInput {
                        folder: &c.folder,
                        file_name: &c.name,
                        size: c.size,
                        mtime_ns: c.mtime_ns,
                        added_at: prev_added.unwrap_or(now),
                        meta,
                        cover: cover_parts(cover),
                    });
                    if prev_added.is_some() {
                        stats.modified += 1;
                    } else {
                        stats.added += 1;
                    }
                }
                Some(Err(e)) => stats.failed.push((Path::new(&c.folder).join(&c.name), e)),
                None => stats
                    .failed
                    .push((Path::new(&c.folder).join(&c.name), "non lu".into())),
            },
        }
    }
    let lib = b.finish();
    stats.build_ms = t_build.elapsed().as_secs_f64() * 1000.0;
    stats.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    (lib, stats)
}
