//! Lecture audio, avec la même interface sur iPhone et sur PC :
//! - **iPhone** ([`ios`]) : `AVQueuePlayer` d'Apple. Le décodage (AAC, MP3, ALAC, FLAC...) se fait
//!   dans le service audio du système, avec l'accélération matérielle et de gros tampons :
//!   pendant la lecture, l'app elle-même ne fait **rien** entre deux morceaux (pas de thread
//!   de décodage, pas de timer). C'est le choix qui consomme le moins de batterie.
//! - **PC** ([`desktop`]) : le moteur d'onde (`onde-audio`), pour tester l'appli mobile dans
//!   une fenêtre au format téléphone.
//!
//! Comme sur PC, le lecteur ne connaît que le morceau en cours et le suivant ; la file
//! d'attente (`onde-core`) décide de l'ordre.

use std::path::Path;

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
pub use ios::Playback;

#[cfg(not(target_os = "ios"))]
mod desktop;
#[cfg(not(target_os = "ios"))]
pub use desktop::Playback;

// Sur PC, une partie n'est produite que par la version iPhone.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
/// Ce que le lecteur signale à l'appli (toujours livré sur le thread UI).
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackEvent {
    /// Le morceau suivant a démarré tout seul (enchaînement).
    Advanced,
    /// Plus rien à lire.
    Ended,
    /// Morceau illisible.
    Failed(String),
    /// iPhone : fin d'un élément du lecteur système (identifié par son adresse), à traduire
    /// par [`Playback::item_ended`].
    ItemEnded { item: usize, failed: bool },
    /// L'app passe au premier plan (`true`) ou en arrière-plan (`false`).
    Foreground(bool),
    /// Le système a interrompu la lecture (appel, alarme, Siri...). Une fin d'interruption
    /// ([`PlaybackEvent::InterruptionEnded`]) suivra peut-être.
    Interrupted,
    /// Fin d'une interruption ; `resume` : le système invite à reprendre la lecture.
    InterruptionEnded { resume: bool },
    /// La sortie audio a disparu (casque débranché, Bluetooth déconnecté) : le système a mis
    /// en pause, et on ne reprend pas tout seul.
    RouteLost,
    /// iPhone : le service audio du système a redémarré ; le lecteur est à recréer.
    ServiceReset,
}

// Sur PC, une partie n'est produite que par la version iPhone.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
/// Commandes venues de l'extérieur de l'app : écran verrouillé, Centre de contrôle,
/// boutons du casque, CarPlay...
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Remote {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(f64),
}

// Sur PC, une partie n'est produite que par la version iPhone.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
/// Informations affichées sur l'écran verrouillé.
pub struct NowPlaying<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration: f64,
    pub elapsed: f64,
    pub playing: bool,
    /// Image de pochette (fichier JPEG), affichée sur l'écran verrouillé.
    pub artwork: Option<&'a Path>,
}

/// Un morceau confié au lecteur : son fichier et sa durée en secondes (0 si inconnue).
pub type Entry<'a> = (&'a Path, f64);

/// Fonctions de rappel : de simples pointeurs de fonction (utilisables depuis n'importe quel
/// thread), qui repassent l'événement au thread UI.
pub type EventSink = fn(PlaybackEvent);
pub type RemoteSink = fn(Remote);

/// Chemin → texte (les API d'Apple veulent une chaîne).
#[allow(dead_code)]
pub(crate) fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
