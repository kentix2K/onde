//! Forme d'onde d'un morceau : le niveau sonore de chaque tranche de temps, pour la barre de
//! progression de « Lecture en cours ».
//!
//! Décoder un morceau entier pour en dessiner 80 barres serait du gâchis (batterie). On lit
//! donc tous les paquets du fichier (peu coûteux : ils ne sont pas décodés), et on n'en décode
//! que quelques-uns par seconde de musique : environ un paquet sur dix.
//!
//! Aucune dépendance au système ni à l'interface. À appeler hors du thread de l'interface.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Paquets décodés à chaque prélèvement ; les premiers ne servent qu'à remettre le décodeur en
/// route (les codecs s'appuient sur les paquets précédents), on ne mesure que les suivants.
const RUN: u32 = 4;
const WARM_UP: u32 = 2;
/// Un prélèvement par seconde de musique (davantage si les tranches sont plus courtes).
const PERIOD_SECS: f64 = 1.0;

/// Niveau (0 à 255) de chacune des `bars` tranches du morceau, la plus forte valant 255.
/// `duration` : durée du morceau en secondes. `None` si le fichier ne se décode pas.
pub fn levels(path: &Path, duration: f64, bars: usize) -> Option<Vec<u8>> {
    if bars == 0 || !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let source = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let track_id = track.id;
    let params = track.codec_params.as_ref()?.audio()?.clone();
    let time_base = track.time_base?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .ok()?;

    let period = PERIOD_SECS.min(duration / bars as f64);
    let mut sums = vec![(0f64, 0u64); bars];
    let mut samples: Vec<f32> = Vec::new();
    let mut next_at = 0.0;
    // Paquets déjà décodés dans le prélèvement en cours (`RUN` : on attend le suivant).
    let mut run = RUN;
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != track_id {
            continue;
        }
        let at = time_base
            .calc_time(packet.pts)
            .map_or(0.0, |t| t.as_secs_f64())
            .max(0.0);
        if run >= RUN {
            if at < next_at {
                continue;
            }
            next_at = at + period;
            run = 0;
            decoder.reset();
        }
        run += 1;
        // Un paquet abîmé est ignoré.
        let Ok(buf) = decoder.decode(&packet) else {
            continue;
        };
        if run <= WARM_UP || buf.frames() == 0 {
            continue;
        }
        buf.copy_to_vec_interleaved(&mut samples);
        let bar = ((at / duration * bars as f64) as usize).min(bars - 1);
        if let Some((sum, count)) = sums.get_mut(bar) {
            *sum += samples
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>();
            *count += samples.len() as u64;
        }
    }
    if sums.iter().all(|&(_, count)| count == 0) {
        return None;
    }
    // Niveau efficace de chaque tranche ; une tranche sans mesure reprend la précédente.
    let mut last = 0.0;
    let rms: Vec<f64> = sums
        .iter()
        .map(|&(sum, count)| {
            if count > 0 {
                last = (sum / count as f64).sqrt();
            }
            last
        })
        .collect();
    let peak = rms.iter().copied().fold(0.0, f64::max);
    if peak <= 0.0 {
        return Some(vec![0; bars]);
    }
    Some(
        rms.iter()
            .map(|v| (v / peak * 255.0).round() as u8)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un WAV de `secs` secondes dont l'amplitude à l'instant `t` (0 à 1) est `amp(t)`.
    fn wav(name: &str, secs: u32, amp: impl Fn(f32) -> f32) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("onde-wave-{}-{name}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let total = secs * 8000;
        if let Ok(mut w) = hound::WavWriter::create(&path, spec) {
            for i in 0..total {
                let s = (i as f32 * 0.3).sin() * amp(i as f32 / total as f32);
                let _ = w.write_sample((s * 32000.0) as i16);
            }
            let _ = w.finalize();
        }
        path
    }

    #[test]
    fn loud_part_stands_out() {
        let path = wav("loud", 20, |t| if t < 0.5 { 0.1 } else { 0.8 });
        let l = levels(&path, 20.0, 10).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        assert_eq!(l.len(), 10);
        assert!(l[..4].iter().all(|&v| v < 60), "{l:?}");
        assert!(l[6..].iter().all(|&v| v > 230), "{l:?}");
    }

    #[test]
    fn silence_and_garbage() {
        let path = wav("silence", 3, |_| 0.0);
        assert_eq!(levels(&path, 3.0, 8), Some(vec![0; 8]));
        let _ = std::fs::write(&path, b"pas de la musique");
        assert_eq!(levels(&path, 3.0, 8), None);
        let _ = std::fs::remove_file(&path);
        assert_eq!(levels(&path, 3.0, 8), None);
        assert_eq!(levels(&path, 0.0, 8), None);
    }
}
