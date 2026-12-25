//! Images côté UI : un thread décode les pochettes (fichiers JPEG) et le thread UI les garde
//! dans un cache **plafonné en octets** (moins récemment utilisées évincées). Rien n'est jamais
//! lu ni décodé sur le thread UI.
//!
//! Un album sans pochette, les favoris et les playlists reçoivent une image **calculée**
//! (`art.rs`), dessinée par le même thread et rangée dans le même cache.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_library::covers::{
    CoverSource, Rgb, cache_key, cover_source, decode_rgb, ensure_size, square_thumbnail,
    thumb_path,
};
use onde_library::{AlbumId, Library};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

use crate::art;

/// Tailles demandées par l'interface (pixels). L'iPhone affiche trois pixels par point.
///
/// `SMALL` : lignes de morceaux et mini-lecteur (52 à 60 points) ; `MEDIUM` : collections et
/// carrousels (82 à 164 points) ; `LARGE` : « Lecture en cours » et grande carte de l'Accueil,
/// l'image d'origine reçue du PC (600 px).
pub const SMALL: u32 = 160;
pub const MEDIUM: u32 = 256;
pub const LARGE: u32 = onde_library::covers::LARGE;

/// Côté des images calculées pour `MEDIUM` et `LARGE` : dégradés doux, l'agrandissement ne se
/// voit pas.
const ART_SIDE: u32 = 320;

/// Plafond de chaque taille, en octets : une trentaine d'images pour les deux premières (un
/// écran en montre une dizaine), deux pour la grande (morceau en cours et suivant).
fn cap(size: u32) -> usize {
    match size {
        SMALL => 2_500_000,
        MEDIUM => 6_000_000,
        _ => 2_200_000,
    }
}

/// Ce que montre une image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    Album(AlbumId),
    /// Motif calculé d'une playlist (0 : favoris).
    Motif(u32),
}

type Key = (Subject, u32);

pub struct Request {
    pub lib: Arc<Library>,
    pub subject: Subject,
    pub size: u32,
}

pub struct Loaded {
    pub subject: Subject,
    pub size: u32,
    pub rgb: Rgb,
    /// Image calculée (l'album n'a pas de pochette, ou sa miniature n'existe pas encore).
    pub generated: bool,
}

/// Pochette d'un album à la taille voulue ; `None` s'il n'en a pas.
fn load(cover_dir: &Path, source: &CoverSource, key: u64, size: u32) -> Option<Rgb> {
    let decode = |p: &Path| decode_rgb(&std::fs::read(p).ok()?).ok();
    let thumb = || decode(&thumb_path(cover_dir, key, MEDIUM));
    match size {
        SMALL => square_thumbnail(&thumb()?, SMALL).ok(),
        MEDIUM => thumb(),
        _ => {
            let full = match source {
                CoverSource::File(p) => decode(p),
                CoverSource::Embedded(_) => ensure_size(source, cover_dir, LARGE)
                    .ok()
                    .and_then(|p| decode(&p)),
            };
            match full {
                Some(rgb) if rgb.width != rgb.height || rgb.width > LARGE => {
                    square_thumbnail(&rgb, LARGE).ok()
                }
                Some(rgb) => Some(rgb),
                None => thumb(),
            }
        }
    }
}

/// Démarre le thread de décodage. Chaque image est passée à `deliver`. Les demandes les plus
/// récentes passent d'abord : dans une longue liste lancée d'un coup de doigt, ce sont les
/// lignes que l'on voit.
pub fn spawn_loader(
    cover_dir: PathBuf,
    deliver: impl Fn(Loaded) + Send + 'static,
) -> Sender<Request> {
    let (tx, rx): (Sender<Request>, Receiver<Request>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-covers".into())
        .spawn(move || {
            // Source de chaque album et sa clé disque, pour l'index courant (un `stat` par
            // source).
            let mut sources: HashMap<AlbumId, Option<(CoverSource, u64)>> = HashMap::new();
            let mut lib_ptr: usize = 0;
            let mut waiting: Vec<Request> = Vec::new();
            loop {
                if waiting.is_empty() {
                    match rx.recv() {
                        Ok(req) => waiting.push(req),
                        Err(_) => return,
                    }
                }
                waiting.extend(rx.try_iter());
                let Some(req) = waiting.pop() else { continue };
                let ptr = Arc::as_ptr(&req.lib) as usize;
                if ptr != lib_ptr {
                    sources.clear();
                    lib_ptr = ptr;
                }
                let side = if req.size == SMALL { SMALL } else { ART_SIDE };
                let (rgb, generated) = match req.subject {
                    Subject::Motif(n) => (art::motif(n, side), false),
                    Subject::Album(album) => {
                        let source = sources.entry(album).or_insert_with(|| {
                            let s = cover_source(&req.lib, album)?;
                            let key = cache_key(&s);
                            Some((s, key))
                        });
                        let found = source
                            .as_ref()
                            .and_then(|(s, key)| load(&cover_dir, s, *key, req.size));
                        match found {
                            Some(rgb) => (rgb, false),
                            None => (art::render(art::seed_for(&req.lib, album), side), true),
                        }
                    }
                };
                deliver(Loaded {
                    subject: req.subject,
                    size: req.size,
                    rgb,
                    generated,
                });
            }
        });
    tx
}

struct Entry {
    image: Image,
    /// Dernière utilisation (compteur du cache).
    used: u64,
    bytes: usize,
    generated: bool,
}

/// Cache d'images du thread UI.
pub struct CoverUi {
    tx: Sender<Request>,
    entries: HashMap<Key, Entry>,
    /// Demandes en cours (pour ne pas redemander).
    pending: HashSet<Key>,
    tick: u64,
}

impl CoverUi {
    pub fn new(tx: Sender<Request>) -> Self {
        CoverUi {
            tx,
            entries: HashMap::new(),
            pending: HashSet::new(),
            tick: 0,
        }
    }

    /// Pochette d'un album si elle est en cache ; sinon, demande son chargement et renvoie
    /// `None`.
    pub fn get(&mut self, lib: &Arc<Library>, album: AlbumId, size: u32) -> Option<Image> {
        self.request(lib, Subject::Album(album), size)
    }

    /// Même chose pour n'importe quel sujet (album ou motif).
    pub fn request(&mut self, lib: &Arc<Library>, subject: Subject, size: u32) -> Option<Image> {
        let key = (subject, size);
        if let Some(image) = self.peek(key) {
            return Some(image);
        }
        if self.pending.insert(key) {
            let _ = self.tx.send(Request {
                lib: lib.clone(),
                subject,
                size,
            });
        }
        None
    }

    /// Pochette d'un album à la taille voulue, ou, le temps qu'elle arrive, une plus petite
    /// déjà en cache.
    pub fn get_best(&mut self, lib: &Arc<Library>, album: AlbumId, size: u32) -> Option<Image> {
        let subject = Subject::Album(album);
        self.request(lib, subject, size)
            .or_else(|| self.peek((subject, MEDIUM)))
            .or_else(|| self.peek((subject, SMALL)))
    }

    fn peek(&mut self, key: Key) -> Option<Image> {
        self.tick += 1;
        let e = self.entries.get_mut(&key)?;
        e.used = self.tick;
        Some(e.image.clone())
    }

    /// Réception d'une image décodée ou calculée.
    pub fn deliver(&mut self, l: Loaded) {
        let key = (l.subject, l.size);
        self.pending.remove(&key);
        let rgb = l.rgb;
        let buf =
            SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&rgb.pixels, rgb.width, rgb.height);
        self.tick += 1;
        self.entries.insert(
            key,
            Entry {
                image: Image::from_rgb8(buf),
                used: self.tick,
                bytes: rgb.pixels.len(),
                generated: l.generated,
            },
        );
        self.trim(l.size);
    }

    /// Évince les images les moins récemment utilisées d'une taille, jusqu'à son plafond.
    fn trim(&mut self, size: u32) {
        let mut same: Vec<(u64, Key, usize)> = self
            .entries
            .iter()
            .filter(|(key, _)| key.1 == size)
            .map(|(&key, e)| (e.used, key, e.bytes))
            .collect();
        let mut total: usize = same.iter().map(|&(_, _, bytes)| bytes).sum();
        if total <= cap(size) {
            return;
        }
        same.sort_unstable_by_key(|&(used, _, _)| used);
        // La plus récente reste toujours.
        same.pop();
        for (_, key, bytes) in same {
            if total <= cap(size) {
                break;
            }
            self.entries.remove(&key);
            total -= bytes;
        }
    }

    /// De nouvelles miniatures ont été générées sur le disque : les pochettes calculées sont
    /// oubliées, pour que les albums qui ont maintenant une vraie image la reçoivent.
    pub fn forget_missing(&mut self) {
        self.entries.retain(|_, e| !e.generated);
    }

    /// Arrière-plan / nouvel index : on libère toutes les images.
    pub fn clear(&mut self) {
        self.entries = HashMap::new();
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(album: AlbumId, size: u32, generated: bool) -> Loaded {
        Loaded {
            subject: Subject::Album(album),
            size,
            rgb: Rgb {
                width: size,
                height: size,
                pixels: vec![0; (size * size * 3) as usize],
            },
            generated,
        }
    }

    #[test]
    fn asks_once_and_keeps_the_most_recent_images() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut covers = CoverUi::new(tx);
        let lib = Arc::new(Library::default());
        assert!(covers.get(&lib, 1, LARGE).is_none());
        assert!(covers.get(&lib, 1, LARGE).is_none());
        assert_eq!(rx.try_iter().count(), 1);
        covers.deliver(loaded(1, LARGE, false));
        covers.deliver(loaded(2, LARGE, false));
        assert!(covers.get(&lib, 1, LARGE).is_some());
        // Deux grandes images au plus : la moins récemment vue (2) s'en va.
        covers.deliver(loaded(3, LARGE, false));
        assert!(covers.get(&lib, 1, LARGE).is_some());
        assert!(covers.get(&lib, 3, LARGE).is_some());
        assert!(covers.get(&lib, 2, LARGE).is_none());
    }

    #[test]
    fn smaller_image_stands_in_and_computed_ones_are_forgotten() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut covers = CoverUi::new(tx);
        let lib = Arc::new(Library::default());
        covers.deliver(loaded(4, SMALL, true));
        assert!(covers.get_best(&lib, 4, LARGE).is_some());
        covers.forget_missing();
        assert!(covers.get_best(&lib, 4, LARGE).is_none());
    }
}
