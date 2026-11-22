//! Enregistrements compacts de l'index : uniquement des nombres (numéros de chaînes, durées,
//! dates), pas de `String` par morceau.

use crate::pool::StrId;

/// Numéro d'un morceau = sa position dans l'index **courant** (change après un rescan).
/// Ce qui doit survivre à un rescan (playlists, favoris, écoutes) se rattache au chemin.
pub type TrackId = u32;
pub type AlbumId = u32;
pub type ArtistId = u32;
pub type FolderId = u32;

/// Format du fichier (déduit de l'extension et du contenu par `lofty`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize,
)]
#[repr(u8)]
pub enum Format {
    Mp3,
    Flac,
    Mp4,
    Ogg,
    Opus,
    Wav,
    Aiff,
    Other,
}

/// Indicateurs d'un morceau (un octet).
pub mod flags {
    /// Une pochette est intégrée au fichier.
    pub const EMBEDDED_COVER: u8 = 1;
    /// Pas de titre dans les tags : le titre affiché est le nom du fichier.
    pub const TITLE_FROM_FILENAME: u8 = 2;
    /// Tags illisibles : seul le nom de fichier est connu.
    pub const NO_TAGS: u8 = 4;
    /// Titre, artiste, album viennent d'une source externe (voir `overlay`), pas des tags.
    pub const EXTERNAL_META: u8 = 8;
}

/// Un morceau. 64 octets, quelle que soit la longueur de ses textes.
#[derive(Debug, Clone, Copy, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct TrackRec {
    pub folder: FolderId,
    pub file_name: StrId,
    pub title: StrId,
    pub artist: StrId,
    pub album_artist: StrId,
    pub album: AlbumId,
    pub genre: StrId,
    pub duration_ms: u32,
    /// Taille et date de modification : clé du scan incrémental.
    pub size: u64,
    pub mtime_ns: i64,
    /// Date d'ajout à la bibliothèque (secondes Unix), conservée d'un scan à l'autre.
    pub added_at: u32,
    pub track_no: u16,
    pub disc_no: u16,
    pub year: u16,
    pub format: Format,
    pub flags: u8,
}

/// Album = (artiste de l'album, titre de l'album). Les morceaux sans album sont regroupés
/// par dossier.
#[derive(Debug, Clone, Copy, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct AlbumRec {
    pub title: StrId,
    pub artist: StrId,
    pub year: u16,
    pub track_count: u32,
    pub duration_ms: u64,
    /// Morceau dont on tire la pochette (intégrée), ou `u32::MAX`.
    pub cover_track: TrackId,
    /// Dossier contenant `cover.jpg`/`folder.jpg`... (pochette fichier), ou `u32::MAX`.
    pub cover_folder: FolderId,
    /// Nom du fichier image dans ce dossier.
    pub cover_file: StrId,
    /// Date d'ajout la plus récente de ses morceaux (vue « Récemment ajoutés »).
    pub added_at: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct ArtistRec {
    pub name: StrId,
    pub track_count: u32,
    pub album_count: u32,
}

pub const NONE: u32 = u32::MAX;
