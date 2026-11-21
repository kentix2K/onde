//! Sortie audio via `cpal` (WASAPI partagé sous Windows, ALSA sous Linux) et **callback
//! temps réel**.
//!
//! Règles du callback (appelé par le système toutes les ~10 ms sur un thread prioritaire) :
//! aucune allocation, aucun verrou, aucun appel système, aucun log. Il lit le ring buffer,
//! applique volume et fondus, publie la position dans un atomique. C'est tout.
//!
//! Pour un seek, on ne vide pas l'ancien ring buffer (impossible côté producteur) : le thread
//! moteur en crée un **nouveau**, déjà rempli, et le passe au callback par une petite file
//! sans verrou. Le callback renvoie l'ancien par une autre file, pour qu'il soit libéré hors
//! du thread temps réel (libérer de la mémoire = appel système potentiel).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::pipeline::OutputFormat;
use crate::{AudioError, Shared, pack_position};

/// Un ring buffer « génération N » : tout seek ou changement de morceau forcé en crée un neuf.
pub(crate) struct Epoch {
    pub id: u16,
    pub cons: rtrb::Consumer<f32>,
}

pub(crate) struct Output {
    stream: cpal::Stream,
    pub fmt: OutputFormat,
    pub name: String,
    /// Taille des blocs demandés par le système (trames), si connue.
    pub period_frames: Option<u32>,
    swap_tx: rtrb::Producer<Epoch>,
    garbage_rx: rtrb::Consumer<Epoch>,
    running: bool,
}

/// Liste des périphériques de sortie (nom affichable).
pub fn output_device_names() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices()
        .map(|it| it.map(|d| d.to_string()).collect())
        .unwrap_or_default()
}

impl Output {
    /// Ouvre le périphérique `preferred` (nom exact) ou, à défaut, celui par défaut du système.
    pub fn open(
        preferred: Option<&str>,
        shared: Arc<Shared>,
        on_error: impl Fn(cpal::Error) + Send + 'static,
    ) -> Result<Output, AudioError> {
        let host = cpal::default_host();
        let device = preferred
            .and_then(|name| host.output_devices().ok()?.find(|d| d.to_string() == name))
            .or_else(|| host.default_output_device())
            .ok_or_else(|| AudioError::Device("aucun périphérique de sortie".into()))?;
        let name = device.to_string();
        let supported = device
            .default_output_config()
            .map_err(|e| AudioError::Device(e.to_string()))?;
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let fmt = OutputFormat {
            rate: config.sample_rate,
            channels: config.channels as usize,
        };

        // Files de passage des ring buffers (capacité fixe, allouées ici, hors temps réel).
        let (swap_tx, swap_rx) = rtrb::RingBuffer::new(4);
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(8);
        let (_, empty) = rtrb::RingBuffer::new(1);
        let state = CallbackState {
            epoch: Epoch { id: 0, cons: empty },
            played: 0,
            swap_rx,
            garbage_tx,
            shared,
            channels: fmt.channels,
            gain: 1.0,
            fade_step: 1.0 / (0.008 * fmt.rate as f32),
            vol: 1.0,
        };
        let stream = match sample_format {
            SampleFormat::F32 => build::<f32>(&device, config, state, on_error),
            SampleFormat::I16 => build::<i16>(&device, config, state, on_error),
            SampleFormat::I32 => build::<i32>(&device, config, state, on_error),
            SampleFormat::U16 => build::<u16>(&device, config, state, on_error),
            SampleFormat::F64 => build::<f64>(&device, config, state, on_error),
            other => {
                return Err(AudioError::Device(format!(
                    "format d'échantillon non géré : {other}"
                )));
            }
        }?;
        let period_frames = stream.buffer_size().ok();
        Ok(Output {
            stream,
            fmt,
            name,
            period_frames,
            swap_tx,
            garbage_rx,
            running: false,
        })
    }

    /// Confie un nouveau ring buffer (déjà rempli) au callback.
    pub fn swap_epoch(&mut self, epoch: Epoch) -> Result<(), AudioError> {
        self.collect_garbage();
        self.swap_tx
            .push(epoch)
            .map_err(|_| AudioError::Device("file de passage pleine".into()))
    }

    /// Libère (ici, hors temps réel) les ring buffers rendus par le callback.
    pub fn collect_garbage(&mut self) {
        while self.garbage_rx.pop().is_ok() {}
    }

    pub fn play(&mut self) -> Result<(), AudioError> {
        if !self.running {
            self.stream
                .play()
                .map_err(|e| AudioError::Device(e.to_string()))?;
            self.running = true;
        }
        Ok(())
    }

    /// Suspend le flux : plus aucun callback, donc 0 % de CPU en pause ou à l'arrêt.
    pub fn pause(&mut self) {
        if self.running {
            let _ = self.stream.pause();
            self.running = false;
        }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut state: CallbackState,
    on_error: impl Fn(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| state.render(out),
            on_error,
            None,
        )
        .map_err(|e| AudioError::Device(e.to_string()))
}

struct CallbackState {
    epoch: Epoch,
    played: u64,
    swap_rx: rtrb::Consumer<Epoch>,
    garbage_tx: rtrb::Producer<Epoch>,
    shared: Arc<Shared>,
    channels: usize,
    /// Gain du fondu pause/reprise (0..1), pour éviter les « clics ».
    gain: f32,
    fade_step: f32,
    /// Volume lissé (rampe par bloc, pour éviter l'effet « fermeture éclair »).
    vol: f32,
}

impl CallbackState {
    /// Code temps réel : pas d'allocation, pas de verrou, pas d'appel système.
    fn render<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T]) {
        // 1. Nouveau ring buffer après un seek ? On l'adopte et on rend l'ancien.
        while let Ok(next) = self.swap_rx.pop() {
            let old = std::mem::replace(&mut self.epoch, next);
            let _ = self.garbage_tx.push(old);
            self.played = 0;
        }

        let ch = self.channels.max(1);
        let frames = out.len() / ch;
        let paused = self.shared.paused.load(Ordering::Relaxed);
        let target_vol = f32::from_bits(self.shared.volume_bits.load(Ordering::Relaxed));
        let vol_inc = (target_vol - self.vol) / frames.max(1) as f32;

        let mut used = 0usize;
        if !(paused && self.gain <= 0.0) {
            let avail = self.epoch.cons.slots() / ch;
            let n = frames.min(avail);
            if let Ok(chunk) = self.epoch.cons.read_chunk(n * ch) {
                let (a, b) = chunk.as_slices();
                let mut src = a.iter().chain(b.iter());
                for frame in out.chunks_exact_mut(ch).take(n) {
                    if paused {
                        self.gain = (self.gain - self.fade_step).max(0.0);
                    } else {
                        self.gain = (self.gain + self.fade_step).min(1.0);
                    }
                    self.vol += vol_inc;
                    let g = self.gain * self.vol;
                    for s in frame.iter_mut() {
                        *s = T::from_sample(src.next().copied().unwrap_or(0.0) * g);
                    }
                    used += 1;
                    if paused && self.gain <= 0.0 {
                        break;
                    }
                }
                chunk.commit(used * ch);
            }
        }
        // Le reste du bloc : silence.
        for s in out[used * ch..].iter_mut() {
            *s = T::from_sample(0.0f32);
        }
        if used < frames && !paused && self.shared.expect_data.load(Ordering::Relaxed) {
            // Données attendues mais absentes : c'est une coupure audible (craquement).
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
        self.vol = target_vol;
        self.played += used as u64;
        self.shared
            .position
            .store(pack_position(self.epoch.id, self.played), Ordering::Release);
    }
}
