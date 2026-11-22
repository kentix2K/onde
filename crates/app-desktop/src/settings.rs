//! Réglages de l'utilisateur (`settings.txt` dans le dossier de données) : un réglage par
//! ligne, `clé=valeur`. Format texte volontairement simple : lisible et réparable à la main.
//! Une ligne illisible est ignorée (valeur par défaut), jamais d'erreur bloquante.

use std::path::Path;

use onde_audio::{EQ_BANDS, EqSettings};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Volume affiché (0 à 100).
    pub volume: f32,
    pub eq: EqSettings,
    /// Nom du préréglage choisi (vide = réglage personnalisé).
    pub eq_preset: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume: 80.0,
            eq: EqSettings::default(),
            eq_preset: "Plat".into(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(path) else {
            return s;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "volume" => {
                    if let Ok(x) = v.parse::<f32>() {
                        s.volume = x.clamp(0.0, 100.0);
                    }
                }
                "eq_enabled" => s.eq.enabled = v == "1",
                "eq_preset" => s.eq_preset = v.to_string(),
                "eq_gains" => {
                    let gains: Vec<f32> =
                        v.split(',').filter_map(|g| g.trim().parse().ok()).collect();
                    if gains.len() == EQ_BANDS.len() {
                        for (dst, g) in s.eq.gains_db.iter_mut().zip(gains) {
                            *dst = g.clamp(-onde_audio::EQ_MAX_DB, onde_audio::EQ_MAX_DB);
                        }
                    }
                }
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let gains: Vec<String> = self.eq.gains_db.iter().map(|g| format!("{g}")).collect();
        format!(
            "volume={}\neq_enabled={}\neq_preset={}\neq_gains={}\n",
            self.volume,
            u8::from(self.eq.enabled),
            self.eq_preset,
            gains.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut gains_db = [0.0; 10];
        gains_db[3] = -2.5;
        let s = Settings {
            volume: 42.5,
            eq: EqSettings {
                enabled: true,
                gains_db,
            },
            eq_preset: String::new(),
        };
        let dir = std::env::temp_dir().join(format!("onde-settings-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("settings.txt");
        std::fs::write(&p, s.to_text()).unwrap();
        assert_eq!(Settings::load(&p), s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
