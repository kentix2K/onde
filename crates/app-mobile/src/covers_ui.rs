//! Pochettes côté UI : un thread décode les miniatures (fichiers JPEG du cache disque) et le
//! thread UI les garde dans un cache **plafonné en octets** (moins récemment utilisées
//! évincées). Rien n'est jamais lu ni décodé sur le thread UI.
//!
//! Un album sans image reçoit une pochette **calculée** (`art.rs` : vagues et lune du thème),
//! dessinée par le même thread, en petite taille, et rangée dans le même cache.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_library::covers::{cache_key, cover_source, decode_rgb, square_thumbnail, thumb_path};
use onde_library::{AlbumId, Library};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

use crate::art::{self, ArtStyle};

/// Plafond du cache d'images (plus bas que sur PC : liste de pochettes plus petite).
pub const CAP_BYTES: usize = 6 * 1024 * 1024;

/// Taille des petites miniatures (lignes de morceaux, mini-lecteur).
pub const SMALL: u32 = 64;

/// Taille intermédiaire (cartes des carrousels de l'Accueil, 112 points de large) : il n'y a
/// pas de fichier de cette taille, le thread de décodage réduit la miniature de 256 px.
/// 77 Ko par image au lieu de 197.
pub const MEDIUM: u32 = 160;

/// Part du cache laissée aux petites miniatures : une longue liste que l'on fait défiler en
/// demande des centaines, il n'en faut que quelques dizaines à la fois (12 Ko chacune).
const SMALL_CAP_BYTES: usize = 1024 * 1024;

/// Côté des pochettes calculées pour une grande demande : le dessin est flou par nature
/// (dégradés, bords adoucis), l'agrandir à l'affichage ne se voit pas ; 77 Ko au lieu de 197.
const ART_LARGE: u32 = 160;

pub struct Request {
    pub lib: Arc<Library>,
    pub album: AlbumId,
    pub size: u32,
    /// Ambiances des pochettes calculées (celles du thème au moment de la demande).
    pub style: ArtStyle,
}

pub struct Loaded {
    pub album: AlbumId,
    pub size: u32,
    pub rgb: onde_library::covers::Rgb,
    /// Pochette calculée (l'album n'a pas d'image, ou sa miniature n'existe pas encore).
    pub generated: bool,
    /// Ambiances avec lesquelles elle a été calculée.
    pub style: ArtStyle,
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
                // Le cache disque n'a que deux tailles (64 et 256 px).
                let file_size = if req.size <= SMALL { SMALL } else { 256 };
                let decoded = key
                    .and_then(|k| std::fs::read(thumb_path(&cover_dir, k, file_size)).ok())
                    .and_then(|bytes| decode_rgb(&bytes).ok())
                    .and_then(|rgb| {
                        if req.size == MEDIUM {
                            square_thumbnail(&rgb, MEDIUM).ok()
                        } else {
                            Some(rgb)
                        }
                    });
                let generated = decoded.is_none();
                let rgb = decoded.unwrap_or_else(|| {
                    let side = if req.size <= SMALL { SMALL } else { ART_LARGE };
                    art::render(art::seed_for(&req.lib, req.album), side, &req.style)
                });
                deliver(Loaded {
                    album: req.album,
                    size: req.size,
                    rgb,
                    generated,
                    style: req.style,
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
    entries: HashMap<(AlbumId, u32), Entry>,
    /// Demandes en cours (pour ne pas redemander).
    pending: HashSet<(AlbumId, u32)>,
    used: usize,
    used_small: usize,
    tick: u64,
    /// Ambiances des pochettes calculées (thème courant).
    style: ArtStyle,
}

impl CoverUi {
    pub fn new(tx: Sender<Request>, style: ArtStyle) -> Self {
        CoverUi {
            tx,
            entries: HashMap::new(),
            pending: HashSet::new(),
            used: 0,
            used_small: 0,
            tick: 0,
            style,
        }
    }

    /// Changement de thème : les pochettes calculées avec les anciennes ambiances sont
    /// oubliées (elles seront redessinées à la prochaine demande). Renvoie `false` si les
    /// ambiances n'ont pas changé.
    pub fn set_style(&mut self, style: ArtStyle) -> bool {
        if style == self.style {
            return false;
        }
        self.style = style;
        self.forget_missing();
        // Les demandes en cours seront refaites : celles d'une pochette calculée reviendront
        // aux anciennes couleurs et seront écartées par `deliver`.
        self.pending.clear();
        true
    }

    /// Image si elle est en cache ; sinon, demande son chargement et renvoie `None`.
    pub fn get(&mut self, lib: &Arc<Library>, album: AlbumId, size: u32) -> Option<Image> {
        self.tick += 1;
        let key = (album, size);
        if let Some(e) = self.entries.get_mut(&key) {
            e.used = self.tick;
            return Some(e.image.clone());
        }
        if self.pending.insert(key) {
            let _ = self.tx.send(Request {
                lib: lib.clone(),
                album,
                size,
                style: self.style,
            });
        }
        None
    }

    /// Réception d'une miniature décodée ou calculée. Renvoie `true` si une image a été
    /// ajoutée.
    pub fn deliver(&mut self, l: Loaded) -> bool {
        let key = (l.album, l.size);
        if l.generated && l.style != self.style {
            // Calculée pour le thème précédent : la nouvelle a déjà été redemandée.
            return false;
        }
        self.pending.remove(&key);
        let rgb = l.rgb;
        let buf =
            SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&rgb.pixels, rgb.width, rgb.height);
        let bytes = rgb.pixels.len();
        self.tick += 1;
        self.remove(key);
        self.entries.insert(
            key,
            Entry {
                image: Image::from_rgb8(buf),
                used: self.tick,
                bytes,
                generated: l.generated,
            },
        );
        self.used += bytes;
        if l.size <= SMALL {
            self.used_small += bytes;
        }
        while self.used_small > SMALL_CAP_BYTES && self.evict_oldest(true) {}
        while self.used > CAP_BYTES && self.entries.len() > 1 && self.evict_oldest(false) {}
        true
    }

    fn remove(&mut self, key: (AlbumId, u32)) {
        if let Some(e) = self.entries.remove(&key) {
            self.used -= e.bytes;
            if key.1 <= SMALL {
                self.used_small -= e.bytes;
            }
        }
    }

    /// Évince l'image la moins récemment utilisée (parmi les petites seulement si
    /// `small_only`). Renvoie `false` s'il n'y avait rien à évincer.
    fn evict_oldest(&mut self, small_only: bool) -> bool {
        let oldest = self
            .entries
            .iter()
            .filter(|(key, _)| !small_only || key.1 <= SMALL)
            .min_by_key(|(_, e)| e.used)
            .map(|(&key, _)| key);
        match oldest {
            Some(key) => {
                self.remove(key);
                true
            }
            None => false,
        }
    }

    /// De nouvelles miniatures ont été générées sur le disque : les pochettes calculées sont
    /// oubliées, pour que les albums qui ont maintenant une vraie image la reçoivent.
    pub fn forget_missing(&mut self) {
        let generated: Vec<(AlbumId, u32)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.generated)
            .map(|(&key, _)| key)
            .collect();
        for key in generated {
            self.remove(key);
        }
    }

    /// Libère toutes les images d'une taille (celles d'un écran que l'on quitte).
    pub fn forget_size(&mut self, size: u32) {
        let keys: Vec<(AlbumId, u32)> = self
            .entries
            .keys()
            .filter(|key| key.1 == size)
            .copied()
            .collect();
        for key in keys {
            self.remove(key);
        }
        self.pending.retain(|key| key.1 != size);
    }

    /// Fenêtre réduite / nouvel index : on libère toutes les images.
    pub fn clear(&mut self) {
        self.entries = HashMap::new();
        self.pending.clear();
        self.used = 0;
        self.used_small = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computed(style: ArtStyle) -> Loaded {
        Loaded {
            album: 3,
            size: SMALL,
            rgb: art::render(1, 8, &style),
            generated: true,
            style,
        }
    }

    #[test]
    fn theme_change_forgets_computed_covers() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut covers = CoverUi::new(tx, ArtStyle::GLACE);
        let lib = Arc::new(Library::default());
        assert!(covers.get(&lib, 3, SMALL).is_none());
        assert!(covers.deliver(computed(ArtStyle::GLACE)));
        assert!(covers.get(&lib, 3, SMALL).is_some());

        // Même thème : rien ne change. Autre thème : la pochette calculée est oubliée, puis
        // redemandée avec les nouvelles ambiances.
        assert!(!covers.set_style(ArtStyle::GLACE));
        assert!(covers.set_style(ArtStyle::MINUIT));
        assert!(covers.get(&lib, 3, SMALL).is_none());
        let asked: Vec<Request> = rx.try_iter().collect();
        assert_eq!(asked.len(), 2);
        assert!(asked.last().is_some_and(|r| r.style == ArtStyle::MINUIT));

        // Une pochette calculée pour l'ancien thème arrive en retard : écartée.
        assert!(!covers.deliver(computed(ArtStyle::GLACE)));
        assert!(covers.deliver(computed(ArtStyle::MINUIT)));
        assert!(covers.get(&lib, 3, SMALL).is_some());
    }
}
