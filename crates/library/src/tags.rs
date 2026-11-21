//! Lecture des métadonnées avec `lofty` (en lecture seule : on n'écrit **jamais** dans les
//! fichiers de l'utilisateur).

use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};

use crate::LibraryError;
use crate::index::TrackMeta;
use crate::model::{Format, flags};

/// Lit titre, artistes, album, numéros, année, genre, durée et présence d'une pochette.
/// Un fichier illisible renvoie une erreur (il sera ignoré et signalé, jamais fatal).
pub fn read_meta(path: &Path) -> Result<TrackMeta, LibraryError> {
    let tagged = Probe::open(path)
        .map_err(|e| LibraryError::Tags(e.to_string()))?
        .options(ParseOptions::new().read_cover_art(true))
        .read()
        .map_err(|e| LibraryError::Tags(e.to_string()))?;

    let format = match tagged.file_type() {
        FileType::Mpeg => Format::Mp3,
        FileType::Flac => Format::Flac,
        FileType::Mp4 => Format::Mp4,
        FileType::Vorbis => Format::Ogg,
        FileType::Opus => Format::Opus,
        FileType::Wav => Format::Wav,
        FileType::Aiff => Format::Aiff,
        _ => Format::Other,
    };
    let mut meta = TrackMeta {
        duration_ms: u32::try_from(tagged.properties().duration().as_millis()).unwrap_or(u32::MAX),
        format: Some(format),
        ..TrackMeta::default()
    };

    match tagged.primary_tag().or_else(|| tagged.first_tag()) {
        Some(tag) => {
            meta.title = clean(tag.title().as_deref());
            meta.artist = clean(tag.artist().as_deref());
            meta.album = clean(tag.album().as_deref());
            meta.genre = clean(tag.genre().as_deref());
            meta.album_artist = clean(tag.get_string(ItemKey::AlbumArtist));
            meta.track_no = tag.track().map_or(0, |n| n.min(u32::from(u16::MAX)) as u16);
            meta.disc_no = tag.disk().map_or(0, |n| n.min(u32::from(u16::MAX)) as u16);
            meta.year = tag.date().map_or(0, |d| d.year);
            if !tag.pictures().is_empty() {
                meta.flags |= flags::EMBEDDED_COVER;
            }
        }
        None => meta.flags |= flags::NO_TAGS,
    }
    if meta.title.is_empty() {
        meta.title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        meta.flags |= flags::TITLE_FROM_FILENAME;
    }
    Ok(meta)
}

/// Nettoie un texte de tag : espaces superflus et caractères nuls (fréquents en ID3v2).
fn clean(s: Option<&str>) -> String {
    let s = s.unwrap_or("");
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if s.contains('\0') {
        s.replace('\0', " / ")
    } else {
        s.to_string()
    }
}

/// Image intégrée d'un fichier (pour générer sa miniature), sans garder le reste des tags.
pub fn read_embedded_cover(path: &Path) -> Option<Vec<u8>> {
    let tagged = Probe::open(path)
        .ok()?
        .options(ParseOptions::new().read_cover_art(true))
        .read()
        .ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let pics = tag.pictures();
    let pic = pics
        .iter()
        .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront)
        .or_else(|| pics.first())?;
    Some(pic.data().to_vec())
}
