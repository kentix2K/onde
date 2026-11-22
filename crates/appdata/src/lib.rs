//! `onde-appdata` : ce que l'appli de bureau et l'appli mobile partagent au-delà de la logique
//! pure : écritures de fichiers en arrière-plan ([`persist`]), sauvegarde des playlists,
//! favoris et écoutes ([`userdata`]), index chemin → morceau ([`pathindex`]).
//! Aucune dépendance à l'UI ni au système d'exploitation.

pub mod pathindex;
pub mod persist;
pub mod userdata;
