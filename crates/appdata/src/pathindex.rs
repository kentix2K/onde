//! Chemin de fichier → numéro de morceau de l'index courant, **sans garder les chemins en
//! mémoire** : une empreinte de 64 bits par morceau (≈ 16 octets avec la table, contre
//! ≈ 150 octets pour une `String` par chemin, soit ~1,3 Mo économisés à 10k morceaux).
//!
//! Chaque résultat est vérifié en reconstruisant le chemin depuis l'index : une collision
//! d'empreintes (improbable) ne peut donc pas donner un mauvais morceau. Les rares chemins en
//! collision au moment de la construction sont gardés en entier à part.

use std::collections::HashMap;

use onde_library::{Library, TrackId};

#[derive(Default)]
pub struct PathIndex {
    by_hash: HashMap<u64, TrackId>,
    collisions: HashMap<String, TrackId>,
    /// Doublons ignorés : chemin ignoré → chemin gardé (playlists qui pointent sur la copie).
    aliases: HashMap<String, String>,
}

/// FNV-1a 64 bits.
fn hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl PathIndex {
    pub fn build(lib: &Library) -> PathIndex {
        let mut idx = PathIndex {
            by_hash: HashMap::with_capacity(lib.track_count()),
            collisions: HashMap::new(),
            aliases: HashMap::new(),
        };
        for id in 0..lib.track_count() as TrackId {
            if let Some(p) = lib.path(id) {
                let s = p.to_string_lossy();
                let h = hash(&s);
                match idx.by_hash.entry(h) {
                    std::collections::hash_map::Entry::Occupied(_) => {
                        idx.collisions.insert(s.into_owned(), id);
                    }
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(id);
                    }
                }
            }
        }
        idx
    }

    pub fn set_aliases(&mut self, aliases: HashMap<String, String>) {
        self.aliases = aliases;
    }

    pub fn get(&self, lib: &Library, path: &str) -> Option<TrackId> {
        self.get_exact(lib, path).or_else(|| {
            self.aliases
                .get(path)
                .and_then(|kept| self.get_exact(lib, kept))
        })
    }

    fn get_exact(&self, lib: &Library, path: &str) -> Option<TrackId> {
        if !self.collisions.is_empty()
            && let Some(&id) = self.collisions.get(path)
        {
            return Some(id);
        }
        let id = *self.by_hash.get(&hash(path))?;
        lib.path(id)
            .is_some_and(|p| p.to_string_lossy() == path)
            .then_some(id)
    }
}
