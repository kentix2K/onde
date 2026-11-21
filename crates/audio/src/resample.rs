//! Rééchantillonnage à ratio fixe (ex. 44,1 kHz → 48 kHz) avec `rubato` (FFT synchrone).
//!
//! Le rééchantillonneur introduit un retard (`output_delay`) : on jette ces premières trames et,
//! en fin de morceau, on « vide » le filtre avec du silence pour récupérer la queue du signal.
//! Résultat : exactement `ceil(entrée × ratio)` trames en sortie, sans décalage ni trou, ce qui
//! préserve l'enchaînement gapless entre deux morceaux.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler as _};

use crate::AudioError;

const CHUNK: usize = 1024;

pub struct Resampler {
    inner: Fft<f32>,
    channels: usize,
    rate_in: u64,
    rate_out: u64,
    /// Entrée en attente (moins d'un bloc complet).
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    /// Trames de retard du filtre restant à jeter en début de flux.
    delay_left: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Resampler {
    pub fn new(rate_in: u32, rate_out: u32, channels: usize) -> Result<Self, AudioError> {
        let inner = Fft::<f32>::new(
            rate_in as usize,
            rate_out as usize,
            CHUNK,
            channels,
            FixedSync::Input,
        )
        .map_err(|e| AudioError::Resample(e.to_string()))?;
        let out_max = inner.output_frames_max();
        let delay = inner.output_delay();
        Ok(Resampler {
            inner,
            channels,
            rate_in: u64::from(rate_in),
            rate_out: u64::from(rate_out),
            pending: Vec::with_capacity(CHUNK * channels * 2),
            out_buf: vec![0.0; out_max * channels],
            delay_left: delay,
            frames_in: 0,
            frames_out: 0,
        })
    }

    /// Nombre exact de trames de sortie correspondant à `frames_in` trames d'entrée (arrondi
    /// supérieur), en entiers pour éviter toute erreur d'arrondi flottant.
    pub fn expected_out(&self, frames_in: u64) -> u64 {
        (u128::from(frames_in) * u128::from(self.rate_out)).div_ceil(u128::from(self.rate_in))
            as u64
    }

    /// Trames d'entrée reçues depuis la création.
    pub fn frames_in(&self) -> u64 {
        self.frames_in
    }

    /// Ajoute des échantillons entrelacés et écrit dans `out` tout ce qui peut déjà sortir.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), AudioError> {
        self.frames_in += (input.len() / self.channels) as u64;
        self.pending.extend_from_slice(input);
        let block = CHUNK * self.channels;
        let mut offset = 0;
        while self.pending.len() - offset >= block {
            self.run_block(offset, None, out)?;
            offset += block;
        }
        self.pending.drain(..offset);
        Ok(())
    }

    /// Fin du morceau : vide le filtre et complète la sortie à la longueur exacte attendue.
    pub fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), AudioError> {
        // Arithmétique entière : en flottant, 44100 × (48000/44100) donne 48000,000…01 → 48001.
        let expected = self.expected_out(self.frames_in);
        let partial = self.pending.len() / self.channels;
        self.pending.resize(CHUNK * self.channels, 0.0);
        self.run_block(0, Some(partial), out)?;
        // Du silence pour pousser la queue du signal hors du filtre.
        let mut guard = 0;
        while self.frames_out < expected && guard < 16 {
            self.pending.fill(0.0);
            self.run_block(0, Some(0), out)?;
            guard += 1;
        }
        // On retire l'éventuel surplus produit par le dernier bloc.
        let surplus = self.frames_out.saturating_sub(expected) as usize;
        let new_len = out.len().saturating_sub(surplus * self.channels);
        out.truncate(new_len);
        self.frames_out -= surplus as u64;
        self.pending.clear();
        Ok(())
    }

    fn run_block(
        &mut self,
        offset: usize,
        partial: Option<usize>,
        out: &mut Vec<f32>,
    ) -> Result<(), AudioError> {
        let block = CHUNK * self.channels;
        let input = &self.pending[offset..offset + block];
        let adapter_in = InterleavedSlice::new(input, self.channels, CHUNK)
            .map_err(|e| AudioError::Resample(e.to_string()))?;
        let cap = self.out_buf.len() / self.channels;
        let mut adapter_out = InterleavedSlice::new_mut(&mut self.out_buf, self.channels, cap)
            .map_err(|e| AudioError::Resample(e.to_string()))?;
        let mut indexing = Indexing::new();
        indexing.partial_len = partial;
        let (_, written) = self
            .inner
            .process_into_buffer(&adapter_in, &mut adapter_out, Some(&indexing))
            .map_err(|e| AudioError::Resample(e.to_string()))?;
        let skip = self.delay_left.min(written);
        self.delay_left -= skip;
        out.extend_from_slice(&self.out_buf[skip * self.channels..written * self.channels]);
        self.frames_out += (written - skip) as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La sortie doit faire exactement `ceil(entrée × ratio)` trames, quel que soit le découpage
    /// des blocs d'entrée (condition du gapless avec rééchantillonnage).
    #[test]
    fn output_length_is_exact_for_any_chunking() {
        for (rin, rout) in [
            (44_100u32, 48_000u32),
            (48_000, 44_100),
            (96_000, 48_000),
            (22_050, 48_000),
        ] {
            for total in [1usize, 999, 4096, 44_100, 100_003] {
                let mut rs = Resampler::new(rin, rout, 2).unwrap();
                let input: Vec<f32> = (0..total * 2)
                    .map(|i| ((i / 2) as f32 * 0.01).sin())
                    .collect();
                let mut out = Vec::new();
                for chunk in input.chunks(2 * 777) {
                    rs.process(chunk, &mut out).unwrap();
                }
                rs.flush(&mut out).unwrap();
                let expected = (total as u64 * u64::from(rout)).div_ceil(u64::from(rin)) as usize;
                assert_eq!(out.len() / 2, expected, "{rin}->{rout}, {total} trames");
            }
        }
    }

    /// Un sinus reste un sinus de même amplitude après rééchantillonnage (pas d'atténuation).
    #[test]
    fn preserves_a_sine() {
        let mut rs = Resampler::new(44_100, 48_000, 1).unwrap();
        let input: Vec<f32> = (0..44_100)
            .map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 44_100.0).sin())
            .collect();
        let mut out = Vec::new();
        rs.process(&input, &mut out).unwrap();
        rs.flush(&mut out).unwrap();
        let core = &out[4800..43_200];
        let rms = (core.iter().map(|x| x * x).sum::<f32>() / core.len() as f32).sqrt();
        assert!(
            (rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
            "RMS {rms}"
        );
    }
}
