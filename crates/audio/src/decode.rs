//! Décodage d'un fichier audio en échantillons `f32` entrelacés, avec `symphonia`.
//!
//! Un [`TrackDecoder`] possède le démultiplexeur (le « conteneur » : MP4, Ogg, FLAC...) et le
//! décodeur du codec. Il est utilisé uniquement par le thread moteur, jamais par le callback.
//!
//! Gapless : les conteneurs indiquent les trames « techniques » à jeter (délai de l'encodeur
//! au début, remplissage à la fin). La plupart des décodeurs symphonia les retirent eux-mêmes ;
//! si un décodeur ne le fait pas (cas de `symphonia-opus` 0.1.3), on les retire ici.

use std::fs::File;
use std::path::Path;
use std::sync::LazyLock;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

use crate::AudioError;

/// Avant la cible d'un seek, on décode (et jette) ce temps-là : les codecs à « mémoire »
/// (réservoir de bits MP3, pré-roll Opus de 80 ms, recouvrement MDCT AAC/Vorbis) ont besoin
/// des paquets précédents pour produire un son correct dès la position demandée.
const SEEK_PREROLL_SECS: f64 = 0.1;

/// Registre des codecs : ceux de symphonia + Opus (pur Rust) en « dernier recours ».
/// `LazyLock` = construit une seule fois, au premier usage, de façon thread-safe.
static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    #[cfg(feature = "opus")]
    {
        // Tier::Fallback : si symphonia publie un jour son propre décodeur Opus, il passera devant.
        use symphonia::core::common::Tier;
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    }
    registry
});

/// Un morceau ouvert, prêt à être décodé.
pub struct TrackDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    /// Fréquence d'échantillonnage du fichier (Hz).
    pub sample_rate: u32,
    /// Nombre de canaux du fichier.
    pub channels: usize,
    /// Durée annoncée par le conteneur, si connue.
    pub duration_secs: Option<f64>,
    /// Délai d'encodeur annoncé par le conteneur (trames à jeter au tout début).
    delay: u32,
    first_packet: bool,
    /// Trames encore à jeter (pré-skip non appliqué par le décodeur).
    manual_skip: usize,
    /// Après un seek : horodatage (unités de `time_base`) avant lequel on jette tout.
    skip_until_ts: Option<i64>,
    scratch: Vec<f32>,
}

impl TrackDecoder {
    /// Ouvre un fichier et prépare le décodeur de sa première piste audio.
    pub fn open(path: &Path) -> Result<Self, AudioError> {
        let file = File::open(path).map_err(AudioError::Io)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| AudioError::Unsupported(e.to_string()))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or(AudioError::NoAudioTrack)?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(AudioError::NoAudioTrack)?
            .clone();
        let track_id = track.id;
        let time_base = track.time_base;
        let delay = track.delay.unwrap_or(0);
        let duration_secs = match (track.time_base, track.duration) {
            (Some(tb), Some(d)) => tb.calc_duration(d).map(|t| t.as_secs_f64()),
            _ => None,
        };
        let decoder = CODECS
            .make_audio_decoder(&params, &AudioDecoderOptions::default().gapless(true))
            .map_err(|e| AudioError::Unsupported(e.to_string()))?;
        let sample_rate = params.sample_rate.ok_or(AudioError::NoAudioTrack)?;
        let channels = params.channels.as_ref().map_or(2, |c| c.count()).max(1);
        Ok(TrackDecoder {
            format,
            decoder,
            track_id,
            time_base,
            sample_rate,
            channels,
            duration_secs,
            delay,
            first_packet: true,
            manual_skip: 0,
            skip_until_ts: None,
            scratch: Vec::new(),
        })
    }

    /// Décode le paquet suivant et **ajoute** ses échantillons entrelacés à `out`.
    /// Renvoie `Ok(false)` à la fin du morceau. Un paquet corrompu est ignoré, pas fatal.
    pub fn decode_next(&mut self, out: &mut Vec<f32>) -> Result<bool, AudioError> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                // Flux Ogg chaînés, etc. : on considère que le morceau est fini.
                Err(SymError::ResetRequired) => return Ok(false),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(e) => return Err(AudioError::Decode(e.to_string())),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let pts = packet.pts.get();
            let dur = packet.dur.get() as usize;
            let trim_start = packet.trim_start.get() as usize;
            let trim_end = packet.trim_end.get() as usize;
            if self.first_packet {
                self.first_packet = false;
                // Délai annoncé mais aucune découpe demandée au 1er paquet : c'est à nous de
                // jeter ces trames (pré-skip Opus avec symphonia-opus 0.1.3).
                if self.delay > 0 && trim_start == 0 && self.skip_until_ts.is_none() {
                    self.manual_skip = self.delay as usize;
                }
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
                Err(e) => return Err(AudioError::Decode(e.to_string())),
            };
            let frames = buf.frames();
            if frames == 0 {
                continue;
            }
            let ch = buf.spec().channels().count().max(1);
            buf.copy_to_vec_interleaved(&mut self.scratch);

            // Portion à garder : [start, end).
            let (mut start, mut end) = (0usize, frames);
            // Le décodeur a rendu le paquet complet alors qu'une découpe était demandée.
            if (trim_start + trim_end) > 0 && frames == dur + trim_start + trim_end {
                start = trim_start;
                end = frames - trim_end;
            }
            if self.manual_skip > 0 {
                let s = self.manual_skip.min(end - start);
                start += s;
                self.manual_skip -= s;
            }
            // Après un seek : on jette tout ce qui précède la cible exacte.
            if let Some(target) = self.skip_until_ts {
                let first_ts = pts + start as i64; // horodatage de la 1re trame gardée
                let delta = target - first_ts;
                if delta > 0 {
                    start += self.ts_to_frames(delta).min(end - start);
                }
                if start < end {
                    self.skip_until_ts = None;
                }
            }
            if start >= end {
                continue;
            }
            if ch == self.channels {
                out.extend_from_slice(&self.scratch[start * ch..end * ch]);
            } else {
                // Sécurité : un paquet au nombre de canaux inattendu est ramené au format annoncé.
                for f in start..end {
                    for c in 0..self.channels {
                        out.push(self.scratch[f * ch + c.min(ch - 1)]);
                    }
                }
            }
            return Ok(true);
        }
    }

    /// Seek précis : à l'échantillon près pour les formats sans perte, et sans artefact pour
    /// les formats avec perte (pré-roll). Renvoie la position atteinte, en secondes.
    pub fn seek(&mut self, secs: f64) -> Result<f64, AudioError> {
        let secs = secs.max(0.0);
        let target = Time::try_from_secs_f64(secs)
            .ok_or_else(|| AudioError::Seek(format!("position invalide : {secs}")))?;
        let preroll = Time::try_from_secs_f64((secs - SEEK_PREROLL_SECS).max(0.0))
            .ok_or_else(|| AudioError::Seek(format!("position invalide : {secs}")))?;
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: preroll,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| AudioError::Seek(e.to_string()))?;
        self.decoder.reset();
        self.first_packet = false;
        self.manual_skip = 0;
        let target_ts = self
            .time_base
            .and_then(|tb| tb.calc_timestamp(target))
            .map_or(seeked.required_ts.get(), |t| t.get());
        self.skip_until_ts = Some(target_ts);
        Ok(self
            .time_base
            .and_then(|tb| tb.calc_time(target_ts.into()))
            .map_or(secs, |t| t.as_secs_f64()))
    }

    fn ts_to_frames(&self, ts: i64) -> usize {
        match self.time_base.and_then(|tb| tb.calc_time(ts.into())) {
            Some(t) => (t.as_secs_f64() * f64::from(self.sample_rate)).round() as usize,
            None => ts.max(0) as usize,
        }
    }
}
