//! Pochettes côté UI : un thread décode les miniatures (fichiers JPEG du cache disque) et le
//! thread UI les garde dans un cache **plafonné en octets** (moins récemment utilisées
//! évincées). Rien n'est jamais lu ni décodé sur le thread UI.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_library::covers::{cache_key, cover_source, decode_rgb, thumb_path};
use onde_library::{AlbumId, Library};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// Plafond du cache d'images de l'UI (PROMPT.md §5 : par ex. 8 Mo).
pub const CAP_BYTES: usize = 8 * 1024 * 1024;

pub struct Request {
    pub lib: Arc<Library>,
    pub album: AlbumId,
    pub size: u32,
}

pub struct Loaded {
    pub album: AlbumId,
    pub size: u32,
    pub rgb: Option<onde_library::covers::Rgb>,
}

/// Démarre le thread de décodage. Chaque miniature décodée est passée à `deliver`.
pub fn spawn_loader(
    cover_dir: PathBuf,
    deliver: impl Fn(Loaded) + Send + 'static,
) -> Sender<Request> {
    let (tx, rx): (Sender<Request>, Receiver<Request>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-covers".into())
        .spawn(move || {
            crate::platform::lower_current_thread_priority();
            // Clé disque de chaque album, pour l'index courant (un `stat` par source).
            let mut keys: HashMap<AlbumId, Option<u64>> = HashMap::new();
            let mut lib_ptr: usize = 0;
            while let Ok(req) = rx.recv() {
                let ptr = Arc::as_ptr(&req.lib) as usize;
                if ptr != lib_ptr {
                    keys.clear();
                    lib_ptr = ptr;
                }
                let key = *keys
                    .entry(req.album)
                    .or_insert_with(|| cover_source(&req.lib, req.album).map(|s| cache_key(&s)));
                let rgb = key
                    .and_then(|k| std::fs::read(thumb_path(&cover_dir, k, req.size)).ok())
                    .and_then(|bytes| decode_rgb(&bytes).ok());
                deliver(Loaded {
                    album: req.album,
                    size: req.size,
                    rgb,
                });
            }
        });
    tx
}

/// Cache d'images du thread UI.
pub struct CoverUi {
    tx: Sender<Request>,
    entries: HashMap<(AlbumId, u32), (Image, u64, usize)>,
    /// Demandes en cours, et albums sans miniature disponible (pour ne pas redemander).
    pending: HashSet<(AlbumId, u32)>,
    missing: HashSet<(AlbumId, u32)>,
    used: usize,
    tick: u64,
}

impl CoverUi {
    pub fn new(tx: Sender<Request>) -> Self {
        CoverUi {
            tx,
            entries: HashMap::new(),
            pending: HashSet::new(),
            missing: HashSet::new(),
            used: 0,
            tick: 0,
        }
    }

    /// Image si elle est en cache ; sinon, demande son chargement et renvoie `None`.
    pub fn get(&mut self, lib: &Arc<Library>, album: AlbumId, size: u32) -> Option<Image> {
        self.tick += 1;
        let key = (album, size);
        if let Some((img, t, _)) = self.entries.get_mut(&key) {
            *t = self.tick;
            return Some(img.clone());
        }
        if !self.pending.contains(&key) && !self.missing.contains(&key) {
            self.pending.insert(key);
            let _ = self.tx.send(Request {
                lib: lib.clone(),
                album,
                size,
            });
        }
        None
    }

    /// Réception d'une miniature décodée. Renvoie `true` si une image a été ajoutée.
    pub fn deliver(&mut self, l: Loaded) -> bool {
        let key = (l.album, l.size);
        self.pending.remove(&key);
        let Some(rgb) = l.rgb else {
            self.missing.insert(key);
            return false;
        };
        let buf =
            SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&rgb.pixels, rgb.width, rgb.height);
        let bytes = rgb.pixels.len();
        self.tick += 1;
        self.entries
            .insert(key, (Image::from_rgb8(buf), self.tick, bytes));
        self.used += bytes;
        while self.used > CAP_BYTES && self.entries.len() > 1 {
            let Some((&oldest, _)) = self.entries.iter().min_by_key(|(_, (_, t, _))| *t) else {
                break;
            };
            if let Some((_, _, b)) = self.entries.remove(&oldest) {
                self.used -= b;
            }
        }
        true
    }

    /// De nouvelles miniatures ont été générées : on peut redemander les absentes.
    pub fn forget_missing(&mut self) {
        self.missing.clear();
    }

    /// Fenêtre réduite / nouvel index : on libère toutes les images.
    pub fn clear(&mut self) {
        self.entries = HashMap::new();
        self.pending.clear();
        self.missing.clear();
        self.used = 0;
    }
}
