//! `onde-library` : bibliothèque musicale. **Aucune dépendance à l'UI ni à Windows.**
//!
//! - [`scan`] : parcours des dossiers, scan incrémental, lecture des tags en parallèle ;
//! - [`index`] : index compact en mémoire (chaînes internées, tris précalculés) ;
//! - [`store`] : snapshot binaire sur disque (rkyv), écrit de façon atomique ;
//! - [`search`] : recherche fuzzy + tolérante aux fautes de frappe ;
//! - [`covers`] : miniatures de pochettes (cache disque + cache mémoire plafonné en octets).
//!
//! Les fichiers de l'utilisateur ne sont **jamais** modifiés : ils sont seulement lus.

pub mod covers;
pub mod index;
pub mod model;
pub mod overlay;
pub mod pool;
pub mod scan;
pub mod search;
pub mod store;
pub mod tags;

pub use index::{Library, LibraryBuilder, TrackMeta, TrackSort, collation_key};
pub use model::{AlbumId, AlbumRec, ArtistRec, Format, TrackId, TrackRec};
pub use overlay::{ExternalMeta, Overlay};
pub use scan::{ScanOptions, ScanProgress, ScanStats, scan};
pub use search::{GroupResult, SearchResult, Searcher, WordFilter};

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("entrée/sortie : {0}")]
    Io(#[from] std::io::Error),
    #[error("tags illisibles : {0}")]
    Tags(String),
    #[error("index : {0}")]
    Store(String),
    #[error("image : {0}")]
    Image(String),
}
