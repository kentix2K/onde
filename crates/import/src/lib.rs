//! `onde-import` : lecture (seule) des données d'autres lecteurs de musique, pour retrouver
//! titres, artistes, pochettes et playlists de fichiers qui n'ont pas de tags.
//!
//! Aucune dépendance à l'UI, à Windows ni au C : un mini-lecteur SQLite en pur Rust
//! ([`sqlite`]), l'interprétation de la base d'eSound ([`esound`]) et leur conversion en
//! métadonnées pour le scan d'`onde-library` ([`external`]), et l'index des dossiers de musique
//! récupérés d'un iPhone par onde ([`iphone`]).

pub mod esound;
pub mod external;
pub mod iphone;
pub mod sqlite;
