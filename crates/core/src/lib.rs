//! `onde-core` : logique pure du lecteur (file d'attente, aléatoire, répétition).
//!
//! Ce crate ne dépend d'**aucune** UI ni d'aucune API système : il sera réutilisé tel quel
//! dans la future version Android.

pub mod queue;

pub use queue::{PlayQueue, Repeat};
