//! `onde-core` : logique pure du lecteur (file d'attente, aléatoire, répétition, playlists,
//! favoris, compteur d'écoutes, format M3U8).
//!
//! Ce crate ne dépend d'**aucune** UI ni d'aucune API système : il sera réutilisé tel quel
//! dans la future version Android.

pub mod m3u;
pub mod playlist;
pub mod queue;

pub use playlist::{Favorites, PlayCounts, Playlist, Playlists};
pub use queue::{PlayQueue, Repeat};
