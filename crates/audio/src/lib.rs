//! `onde-audio` : moteur de lecture d'onde. **Aucune dépendance à l'UI.**
//!
//! Architecture (3 threads) :
//! - **thread appelant** (UI ou CLI) : envoie des [`Command`] via [`Player`], lit des [`Event`]
//!   et un [`Status`]. Ne bloque jamais (envois non bloquants, lectures d'atomiques).
//! - **thread moteur** (`onde-audio`) : décode, rééchantillonne, remplit le ring buffer,
//!   gère seek / file d'attente / périphérique. Il dort tant que le tampon est assez plein.
//! - **callback audio** (thread du système) : temps réel strict, voir [`output`].

mod decode;
mod engine;
pub mod eq;
mod output;
pub mod pipeline;
mod resample;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub use decode::TrackDecoder;
pub use eq::{EQ_BANDS, EQ_MAX_DB, EQ_PRESETS, EqSettings};
pub use output::output_device_names;
pub use pipeline::{OutputFormat, PipeEvent, Pipeline};

/// Erreurs du moteur. `thiserror` génère `Display` et `Error` à partir des attributs.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("lecture du fichier impossible : {0}")]
    Io(#[from] std::io::Error),
    #[error("format ou codec non pris en charge : {0}")]
    Unsupported(String),
    #[error("aucune piste audio")]
    NoAudioTrack,
    #[error("erreur de décodage : {0}")]
    Decode(String),
    #[error("seek impossible : {0}")]
    Seek(String),
    #[error("rééchantillonnage : {0}")]
    Resample(String),
    #[error("périphérique audio : {0}")]
    Device(String),
    #[error("le moteur audio est arrêté")]
    EngineGone,
}

/// Ordres envoyés au moteur.
#[derive(Debug, Clone)]
pub enum Command {
    /// Remplace la file d'attente et lit le morceau `start` à partir de `start_secs`.
    Load {
        queue: Vec<PathBuf>,
        start: usize,
        start_secs: f64,
    },
    /// Ajoute des morceaux en fin de file.
    Append(Vec<PathBuf>),
    /// Remplace les morceaux qui suivent celui qu'on entend (édition de la file, aléatoire,
    /// répétition) sans couper le morceau en cours. Ignoré si le suivant est déjà en cours de
    /// préparation (dernières ~400 ms du morceau).
    SetUpcoming(Vec<PathBuf>),
    Pause,
    Resume,
    TogglePause,
    /// Position absolue dans le morceau en cours, en secondes.
    Seek(f64),
    /// Déplacement relatif (secondes, négatif = en arrière).
    SeekBy(f64),
    Next,
    Previous,
    Stop,
    /// Volume linéaire 0.0..=1.0.
    SetVolume(f32),
    /// Égaliseur (appliqué aussi aux morceaux suivants et après un seek).
    SetEq(EqSettings),
    /// Vitesse de lecture, hauteur comprise (1.0 = normale ; nightcore > 1, daycore < 1).
    SetSpeed(f64),
    /// Choisit un périphérique par nom (`None` = celui par défaut du système).
    SetDevice(Option<String>),
    Quit,
    /// Interne : erreur remontée par le flux audio (périphérique débranché, etc.).
    #[doc(hidden)]
    StreamError {
        fatal: bool,
        message: String,
    },
}

/// Ce qui se passe, dans l'ordre où on l'entend (et non où on le décode).
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    TrackStarted {
        index: usize,
        path: PathBuf,
        duration_secs: Option<f64>,
    },
    TrackFailed {
        index: usize,
        path: PathBuf,
        error: String,
    },
    EndOfQueue,
    DeviceOpened {
        name: String,
        rate: u32,
        channels: usize,
        period_frames: Option<u32>,
    },
    DeviceError(String),
    /// Seek effectué : `latency_ms` = de la commande jusqu'aux nouvelles données prêtes.
    Seeked {
        position_secs: f64,
        latency_ms: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

/// Photographie de l'état de lecture (calculée à la demande, sans attendre le moteur).
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub state: PlayState,
    pub index: Option<usize>,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub volume: f32,
    /// Nombre de blocs audio servis incomplets alors que des données étaient attendues.
    pub underruns: u64,
    pub device: Option<String>,
}

/// État partagé avec le callback audio : uniquement des atomiques (lecture/écriture sans verrou).
pub(crate) struct Shared {
    /// Génération du ring buffer (16 bits hauts) + trames jouées dans cette génération.
    pub position: AtomicU64,
    pub paused: AtomicBool,
    pub volume_bits: AtomicU32,
    pub underruns: AtomicU64,
    /// Faux en fin de file : un tampon vide n'est alors pas une coupure.
    pub expect_data: AtomicBool,
}

pub(crate) fn pack_position(epoch: u16, frames: u64) -> u64 {
    (u64::from(epoch) << 48) | (frames & ((1 << 48) - 1))
}

pub(crate) fn unpack_position(v: u64) -> (u16, u64) {
    ((v >> 48) as u16, v & ((1 << 48) - 1))
}

/// Repère de la chronologie : « à la trame `at_frame` de la génération courante commence le
/// morceau `index`, à `offset_secs` dans le fichier ».
#[derive(Debug, Clone)]
pub(crate) struct Mark {
    pub at_frame: u64,
    pub index: usize,
    pub offset_secs: f64,
    pub duration_secs: Option<f64>,
    /// Vitesse de lecture du morceau : une seconde de son joué = `speed` secondes du fichier.
    pub speed: f64,
}

/// Chronologie de la génération courante, partagée entre moteur et appelant (hors temps réel).
#[derive(Debug, Default)]
pub(crate) struct Timeline {
    pub epoch: u16,
    pub rate: u32,
    pub marks: Vec<Mark>,
    pub state: Option<PlayState>,
    pub device: Option<String>,
}

impl Timeline {
    /// Morceau entendu et position dans ce morceau, pour `played` trames jouées.
    pub fn locate(&self, epoch: u16, played: u64) -> Option<(usize, f64, Option<f64>)> {
        let played = if epoch == self.epoch { played } else { 0 };
        let mark = self.marks.iter().rev().find(|m| m.at_frame <= played)?;
        let pos = mark.offset_secs
            + (played - mark.at_frame) as f64 / f64::from(self.rate.max(1)) * mark.speed;
        Some((mark.index, pos, mark.duration_secs))
    }
}

/// Poignée vers le moteur audio. La détruire arrête proprement le moteur.
pub struct Player {
    cmd_tx: crossbeam_channel::Sender<Command>,
    events: crossbeam_channel::Receiver<Event>,
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Timeline>>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Démarre le thread moteur et ouvre le périphérique audio par défaut.
    pub fn new() -> Result<Player, AudioError> {
        let shared = Arc::new(Shared {
            position: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
            underruns: AtomicU64::new(0),
            expect_data: AtomicBool::new(false),
        });
        let timeline = Arc::new(Mutex::new(Timeline::default()));
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, events) = crossbeam_channel::unbounded();
        let thread = engine::spawn(
            shared.clone(),
            timeline.clone(),
            cmd_tx.clone(),
            cmd_rx,
            ev_tx,
        )?;
        Ok(Player {
            cmd_tx,
            events,
            shared,
            timeline,
            thread: Some(thread),
        })
    }

    /// Envoie un ordre (non bloquant).
    pub fn send(&self, cmd: Command) -> Result<(), AudioError> {
        self.cmd_tx.send(cmd).map_err(|_| AudioError::EngineGone)
    }

    /// File des événements (à lire avec `try_recv`, `recv` ou `recv_timeout`).
    pub fn events(&self) -> &crossbeam_channel::Receiver<Event> {
        &self.events
    }

    /// État courant, calculé sans attendre le moteur.
    pub fn status(&self) -> Status {
        let (epoch, played) = unpack_position(self.shared.position.load(Ordering::Acquire));
        let tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
        let located = tl.locate(epoch, played);
        Status {
            state: tl.state.unwrap_or(PlayState::Stopped),
            index: located.map(|l| l.0),
            position_secs: located.map_or(0.0, |l| l.1),
            duration_secs: located.and_then(|l| l.2),
            volume: f32::from_bits(self.shared.volume_bits.load(Ordering::Relaxed)),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            device: tl.device.clone(),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_packing_roundtrips() {
        for (e, f) in [(0u16, 0u64), (1, 48_000), (u16::MAX, (1 << 48) - 1)] {
            assert_eq!(unpack_position(pack_position(e, f)), (e, f));
        }
    }

    #[test]
    fn timeline_locates_the_track_being_heard() {
        let tl = Timeline {
            epoch: 3,
            rate: 48_000,
            marks: vec![
                Mark {
                    at_frame: 0,
                    index: 4,
                    offset_secs: 30.0,
                    duration_secs: Some(200.0),
                    speed: 1.0,
                },
                Mark {
                    at_frame: 96_000,
                    index: 5,
                    offset_secs: 0.0,
                    duration_secs: Some(10.0),
                    speed: 1.0,
                },
            ],
            state: Some(PlayState::Playing),
            device: None,
        };
        // 1 s après le début de la génération : 31 s dans le morceau 4 (on avait seeké à 30 s).
        assert_eq!(tl.locate(3, 48_000), Some((4, 31.0, Some(200.0))));
        // Après la jonction gapless : morceau 5, à 0,5 s.
        assert_eq!(tl.locate(3, 120_000), Some((5, 0.5, Some(10.0))));
        // Le callback joue encore l'ancienne génération : on annonce le début de la nouvelle.
        assert_eq!(tl.locate(2, 999_999), Some((4, 30.0, Some(200.0))));
    }
}
