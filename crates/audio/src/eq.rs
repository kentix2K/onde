//! Égaliseur graphique 10 bandes (31 Hz → 16 kHz, une bande par octave).
//!
//! - Chaque bande est un filtre « en cloche » (peaking, formules RBJ de l'Audio EQ Cookbook),
//!   calculé en `f64` : à basse fréquence, les filtres en `f32` deviennent bruités.
//! - Le traitement se fait sur le thread moteur, **avant** le rééchantillonnage, donc à la
//!   fréquence du fichier (44,1 kHz en général) plutôt qu'à celle de la sortie (jusqu'à
//!   192 kHz) : 4 fois moins de calcul. Contrepartie : un réglage s'entend avec le délai du
//!   tampon de sortie (≤ 400 ms).
//! - Égaliseur désactivé, ou toutes les bandes à 0 dB : aucun calcul (le signal est intact).
//! - Préampli automatique : si une bande monte de +6 dB, tout le signal baisse de 6 dB, pour
//!   éviter la saturation.

/// Fréquences centrales des bandes, en Hz.
pub const EQ_BANDS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// Gain maximal d'une bande, en dB (dans les deux sens).
pub const EQ_MAX_DB: f32 = 12.0;

/// Préréglages (gains en dB pour chaque bande de [`EQ_BANDS`]).
pub const EQ_PRESETS: &[(&str, [f32; 10])] = &[
    ("Plat", [0.0; 10]),
    (
        "Basses+",
        [6.0, 5.5, 4.5, 2.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0],
    ),
    ("Aigus+", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 3.5, 5.0, 6.0]),
    (
        "Voix",
        [-2.0, -2.0, -1.0, 0.5, 2.5, 3.5, 3.0, 1.5, 0.0, -1.0],
    ),
    ("Pop", [-1.0, 0.0, 1.5, 3.0, 3.5, 2.5, 1.0, 0.0, -0.5, -1.0]),
    (
        "Rock",
        [4.5, 3.5, 2.0, -0.5, -1.5, -1.0, 1.0, 2.5, 3.5, 4.0],
    ),
    (
        "Électro",
        [5.0, 4.5, 2.0, 0.0, -1.5, 0.0, 1.0, 2.5, 4.0, 4.5],
    ),
    (
        "Hip-hop",
        [5.0, 4.5, 2.5, 1.0, -0.5, -0.5, 1.0, 0.0, 1.5, 2.5],
    ),
    ("Jazz", [3.0, 2.0, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0]),
    (
        "Classique",
        [3.0, 2.0, 1.5, 1.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.5],
    ),
    (
        "Acoustique",
        [3.0, 2.5, 2.0, 1.0, 1.0, 1.0, 2.0, 2.5, 2.0, 1.5],
    ),
    (
        "Soirée",
        [6.0, 4.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0, 4.0, 5.0],
    ),
];

/// Réglage de l'égaliseur (ce que l'UI envoie au moteur).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqSettings {
    pub enabled: bool,
    pub gains_db: [f32; 10],
}

impl Default for EqSettings {
    fn default() -> Self {
        EqSettings {
            enabled: false,
            gains_db: [0.0; 10],
        }
    }
}

impl EqSettings {
    /// Vrai si l'égaliseur modifie réellement le signal.
    pub fn is_active(&self) -> bool {
        self.enabled && self.gains_db.iter().any(|g| g.abs() > 0.01)
    }
}

#[derive(Clone, Copy, Default)]
struct Coefs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

/// Filtre en cloche RBJ, normalisé (a0 = 1).
fn peaking(freq: f64, gain_db: f64, q: f64, rate: f64) -> Coefs {
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f64::consts::PI * freq / rate;
    let alpha = w0.sin() / (2.0 * q);
    let cos = w0.cos();
    let a0 = 1.0 + alpha / a;
    Coefs {
        b0: (1.0 + alpha * a) / a0,
        b1: (-2.0 * cos) / a0,
        b2: (1.0 - alpha * a) / a0,
        a1: (-2.0 * cos) / a0,
        a2: (1.0 - alpha / a) / a0,
    }
}

/// Q d'un filtre d'une octave de large.
const Q_OCTAVE: f64 = 1.41;

/// État de l'égaliseur dans le pipeline : coefficients des bandes actives + mémoire des
/// filtres (forme transposée directe II, 2 valeurs par canal et par bande).
pub struct Equalizer {
    settings: EqSettings,
    rate: u32,
    channels: usize,
    bands: Vec<Coefs>,
    /// `state[canal * bandes + bande] = (z1, z2)`.
    state: Vec<(f64, f64)>,
    preamp: f32,
    dirty: bool,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Equalizer {
    pub fn new() -> Self {
        Equalizer {
            settings: EqSettings::default(),
            rate: 0,
            channels: 0,
            bands: Vec::new(),
            state: Vec::new(),
            preamp: 1.0,
            dirty: true,
        }
    }

    pub fn set(&mut self, s: EqSettings) {
        if s != self.settings {
            self.settings = s;
            self.dirty = true;
        }
    }

    pub fn settings(&self) -> EqSettings {
        self.settings
    }

    /// Recalcule les coefficients pour (fréquence, canaux). La mémoire des filtres est gardée
    /// si seule la courbe change (pas de clic), remise à zéro si le format change.
    fn rebuild(&mut self, rate: u32, channels: usize) {
        let format_changed = rate != self.rate || channels != self.channels;
        self.rate = rate;
        self.channels = channels;
        let old_len = self.bands.len();
        self.bands.clear();
        for (&f, &g) in EQ_BANDS.iter().zip(&self.settings.gains_db) {
            // Une bande au-delà de ~Nyquist n'a pas de sens (fichiers à 22 kHz, par ex.).
            if g.abs() > 0.01 && f64::from(f) < 0.45 * f64::from(rate) {
                self.bands.push(peaking(
                    f64::from(f),
                    f64::from(g.clamp(-EQ_MAX_DB, EQ_MAX_DB)),
                    Q_OCTAVE,
                    f64::from(rate),
                ));
            }
        }
        if format_changed || self.bands.len() != old_len {
            self.state = vec![(0.0, 0.0); self.bands.len() * channels];
        }
        let max_boost = self
            .settings
            .gains_db
            .iter()
            .fold(0.0f32, |m, &g| m.max(g))
            .min(EQ_MAX_DB);
        self.preamp = 10f32.powf(-max_boost / 20.0);
        self.dirty = false;
    }

    /// Le format du flux change (nouveau morceau à une autre fréquence, seek) : on oublie la
    /// mémoire des filtres.
    pub fn reset(&mut self) {
        self.state.fill((0.0, 0.0));
    }

    /// Applique l'égaliseur sur des échantillons entrelacés (`channels` canaux, `rate` Hz).
    pub fn process(&mut self, data: &mut [f32], channels: usize, rate: u32) {
        if !self.settings.is_active() || channels == 0 || rate == 0 {
            return;
        }
        if self.dirty || rate != self.rate || channels != self.channels {
            self.rebuild(rate, channels);
        }
        // Une seule passe par canal : chaque échantillon traverse toutes les bandes à la suite
        // (la mémoire des filtres reste dans le cache, et le signal n'est lu qu'une fois).
        let nb = self.bands.len();
        for ch in 0..channels {
            let st = &mut self.state[ch * nb..(ch + 1) * nb];
            let mut i = ch;
            while i < data.len() {
                let mut x = f64::from(data[i]);
                for (c, z) in self.bands.iter().zip(st.iter_mut()) {
                    let y = c.b0 * x + z.0;
                    z.0 = c.b1 * x - c.a1 * y + z.1;
                    z.1 = c.b2 * x - c.a2 * y;
                    x = y;
                }
                data[i] = x as f32;
                i += channels;
            }
            // Évite les nombres dénormalisés (très lents) quand le signal s'éteint.
            for z in st.iter_mut() {
                if z.0.abs() < 1e-25 {
                    z.0 = 0.0;
                }
                if z.1.abs() < 1e-25 {
                    z.1 = 0.0;
                }
            }
        }
        if self.preamp != 1.0 {
            for v in data.iter_mut() {
                *v *= self.preamp;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: u32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * 0.5)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Gain mesuré (dB) d'une sinusoïde mono traversant l'égaliseur, régime établi.
    fn measured_gain(eq: &mut Equalizer, freq: f32) -> f32 {
        let rate = 44_100;
        let input = sine(freq, rate, 1.0);
        let mut out = input.clone();
        eq.reset();
        eq.process(&mut out, 1, rate);
        let tail = input.len() / 2;
        20.0 * (rms(&out[tail..]) / rms(&input[tail..])).log10()
    }

    #[test]
    fn disabled_or_flat_is_bit_exact() {
        let input = sine(440.0, 44_100, 0.1);
        let mut eq = Equalizer::new();
        let mut out = input.clone();
        eq.process(&mut out, 1, 44_100);
        assert_eq!(out, input);
        eq.set(EqSettings {
            enabled: true,
            gains_db: [0.0; 10],
        });
        eq.process(&mut out, 1, 44_100);
        assert_eq!(out, input);
    }

    #[test]
    fn band_gain_matches_setting() {
        let mut gains = [0.0; 10];
        gains[5] = -6.0; // 1 kHz : une coupure, donc pas de préampli
        let mut eq = Equalizer::new();
        eq.set(EqSettings {
            enabled: true,
            gains_db: gains,
        });
        let at_1k = measured_gain(&mut eq, 1000.0);
        assert!((at_1k + 6.0).abs() < 0.3, "1 kHz : {at_1k} dB");
        // Deux octaves plus loin, l'effet est presque nul.
        let at_4k = measured_gain(&mut eq, 4000.0);
        assert!(at_4k.abs() < 0.8, "4 kHz : {at_4k} dB");
    }

    #[test]
    fn boost_is_compensated_by_preamp() {
        let mut gains = [0.0; 10];
        gains[1] = 6.0; // 62 Hz
        let mut eq = Equalizer::new();
        eq.set(EqSettings {
            enabled: true,
            gains_db: gains,
        });
        // 62 Hz : +6 dB de la bande, −6 dB de préampli → ~0 dB ; ailleurs : −6 dB.
        let at_62 = measured_gain(&mut eq, 62.0);
        assert!(at_62.abs() < 0.5, "62 Hz : {at_62} dB");
        let at_4k = measured_gain(&mut eq, 4000.0);
        assert!((at_4k + 6.0).abs() < 0.5, "4 kHz : {at_4k} dB");
    }

    #[test]
    fn presets_are_in_range() {
        for (name, g) in EQ_PRESETS {
            assert!(g.iter().all(|v| v.abs() <= EQ_MAX_DB), "{name}");
        }
    }
}
