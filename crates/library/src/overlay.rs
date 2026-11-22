//! Métadonnées **externes** : titre, artiste, album et pochette venant d'ailleurs que des tags
//! (par exemple de la base d'un autre lecteur, voir `onde-import`), pour des fichiers qui n'ont
//! pas de tags. Les fichiers eux-mêmes ne sont jamais modifiés : ces informations ne vivent que
//! dans l'index d'onde.
//!
//! Règles d'application pendant le scan :
//! - seulement pour un fichier **sans titre dans ses tags** (les vrais tags gardent la priorité) ;
//! - un morceau enrichi porte l'indicateur `flags::EXTERNAL_META` ; si la source externe ne le
//!   connaît plus, il est relu depuis le fichier au scan suivant ;
//! - si aucune source n'est fournie au scan (`ScanOptions::overlay = None`), les morceaux déjà
//!   enrichis restent tels quels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub track_no: u16,
    pub year: u16,
    /// Image de pochette (fichier image), si la source en a une.
    pub cover: Option<PathBuf>,
}

/// Métadonnées externes, par chemin complet de fichier audio.
#[derive(Debug, Default, Clone)]
pub struct Overlay {
    by_path: HashMap<PathBuf, ExternalMeta>,
    /// Doublons à ne pas indexer : fichier ignoré → fichier gardé.
    hidden: HashMap<PathBuf, PathBuf>,
}

impl Overlay {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&mut self, path: PathBuf, meta: ExternalMeta) {
        self.by_path.insert(path, meta);
    }
    pub fn get(&self, path: &Path) -> Option<&ExternalMeta> {
        self.by_path.get(path)
    }
    /// `dup` est une copie de `kept` : le scan ne l'indexe pas (le fichier n'est pas touché).
    pub fn hide(&mut self, dup: PathBuf, kept: PathBuf) {
        self.hidden.insert(dup, kept);
    }
    pub fn is_hidden(&self, path: &Path) -> bool {
        self.hidden.contains_key(path)
    }
    /// Doublons ignorés : (fichier ignoré, fichier gardé).
    pub fn hidden(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.hidden.iter().map(|(a, b)| (a.as_path(), b.as_path()))
    }
    /// Ajoute les informations d'une autre source (en cas de doublon, l'autre l'emporte).
    pub fn extend(&mut self, other: Overlay) {
        self.by_path.extend(other.by_path);
        self.hidden.extend(other.hidden);
    }
    pub fn len(&self) -> usize {
        self.by_path.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}
