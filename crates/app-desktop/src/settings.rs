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
    /// Les playlists d'eSound ont déjà été importées (on ne les réimporte jamais).
    pub esound_imported: bool,
    /// Lecture aléatoire, et répétition (0 : non, 1 : tout, 2 : un morceau).
    pub shuffle: bool,
    pub repeat: u8,
    /// Vitesse de lecture nightcore / daycore (hauteur comprise) : activée ?, et valeur.
    pub speed_enabled: bool,
    pub speed: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume: 80.0,
            eq: EqSettings::default(),
            eq_preset: "Plat".into(),
            esound_imported: false,
            shuffle: false,
            repeat: 0,
            speed_enabled: false,
            speed: 1.0,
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
                "esound_playlists_imported" => s.esound_imported = v == "1",
                "shuffle" => s.shuffle = v == "1",
                "speed_enabled" => s.speed_enabled = v == "1",
                "speed" => s.speed = v.parse::<f32>().map_or(1.0, |x| x.clamp(0.7, 1.4)),
                "repeat" => s.repeat = v.parse::<u8>().map_or(0, |r| r.min(2)),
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
            "volume={}\neq_enabled={}\neq_preset={}\neq_gains={}\nesound_playlists_imported={}\nshuffle={}\nrepeat={}\nspeed_enabled={}\nspeed={}\n",
            self.volume,
            u8::from(self.eq.enabled),
            self.eq_preset,
            gains.join(","),
            u8::from(self.esound_imported),
            u8::from(self.shuffle),
            self.repeat,
            u8::from(self.speed_enabled),
            self.speed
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
            esound_imported: true,
            shuffle: true,
            repeat: 2,
            speed_enabled: true,
            speed: 1.25,
        };
        let dir = std::env::temp_dir().join(format!("onde-settings-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("settings.txt");
        std::fs::write(&p, s.to_text()).unwrap();
        assert_eq!(Settings::load(&p), s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
