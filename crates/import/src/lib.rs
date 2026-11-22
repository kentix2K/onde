//! `onde-import` : lecture (seule) des données d'autres lecteurs de musique, pour retrouver
//! titres, artistes, pochettes et playlists de fichiers qui n'ont pas de tags.
//!
//! **Aucune dépendance** (ni UI, ni Windows, ni C) : un mini-lecteur SQLite en pur Rust
//! ([`sqlite`]) et l'interprétation de la base d'eSound ([`esound`]).

pub mod esound;
pub mod sqlite;
