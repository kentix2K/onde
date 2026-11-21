//! Chaînes internées : toutes les chaînes de la bibliothèque vivent dans **un seul** tampon.
//!
//! Une chaîne est désignée par un [`StrId`] (`u32`) : son numéro dans le pool. Un artiste
//! présent sur 300 morceaux n'est stocké qu'une fois. Comparé à une `String` par champ et par
//! morceau, on évite une allocation (et ses 24 octets d'en-tête) par chaîne.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

/// Numéro d'une chaîne dans le [`StringPool`].
pub type StrId = u32;

/// La chaîne vide a toujours le numéro 0.
pub const EMPTY: StrId = 0;

/// Tampon unique de chaînes + fin de chaque chaîne. Sérialisable tel quel (rkyv).
#[derive(Debug, Clone, Default, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct StringPool {
    data: String,
    /// `ends[i]` = position de fin de la chaîne `i` dans `data`.
    ends: Vec<u32>,
}

impl StringPool {
    pub fn get(&self, id: StrId) -> &str {
        let i = id as usize;
        let end = self.ends.get(i).copied().unwrap_or(0) as usize;
        let start = if i == 0 {
            0
        } else {
            self.ends.get(i - 1).copied().unwrap_or(0) as usize
        };
        self.data.get(start..end).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Octets occupés en mémoire (hors en-têtes).
    pub fn heap_bytes(&self) -> usize {
        self.data.capacity() + self.ends.capacity() * 4
    }

    fn push(&mut self, s: &str) -> StrId {
        self.data.push_str(s);
        self.ends.push(self.data.len() as u32);
        (self.ends.len() - 1) as StrId
    }

    fn shrink(&mut self) {
        self.data.shrink_to_fit();
        self.ends.shrink_to_fit();
    }
}

/// Construction d'un pool sans doublons. La table de hachage ne contient que des empreintes
/// 64 bits (pas de copie des chaînes) ; elle est jetée une fois le pool terminé.
pub struct Interner {
    pool: StringPool,
    map: HashMap<u64, StrId>,
    /// Collisions d'empreintes (rarissimes) : on compare les chaînes.
    overflow: Vec<(u64, StrId)>,
    hasher: std::collections::hash_map::RandomState,
}

impl Default for Interner {
    fn default() -> Self {
        Self::new()
    }
}

impl Interner {
    pub fn new() -> Self {
        let mut i = Interner {
            pool: StringPool::default(),
            map: HashMap::new(),
            overflow: Vec::new(),
            hasher: std::collections::hash_map::RandomState::new(),
        };
        let id = i.pool.push("");
        let h = i.hash("");
        i.map.insert(h, id);
        i
    }

    fn hash(&self, s: &str) -> u64 {
        let mut h = self.hasher.build_hasher();
        h.write(s.as_bytes());
        h.finish()
    }

    /// Renvoie le numéro de `s`, en l'ajoutant au pool s'il n'y est pas encore.
    pub fn intern(&mut self, s: &str) -> StrId {
        let h = self.hash(s);
        match self.map.get(&h) {
            Some(&id) if self.pool.get(id) == s => id,
            Some(_) => {
                if let Some(&(_, id)) = self
                    .overflow
                    .iter()
                    .find(|(oh, id)| *oh == h && self.pool.get(*id) == s)
                {
                    return id;
                }
                let id = self.pool.push(s);
                self.overflow.push((h, id));
                id
            }
            None => {
                let id = self.pool.push(s);
                self.map.insert(h, id);
                id
            }
        }
    }

    pub fn pool(&self) -> &StringPool {
        &self.pool
    }

    pub fn finish(mut self) -> StringPool {
        self.pool.shrink();
        self.pool
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interning_dedups_and_roundtrips() {
        let mut i = Interner::new();
        let a = i.intern("Daft Punk");
        let b = i.intern("Air");
        let c = i.intern("Daft Punk");
        assert_eq!(a, c);
        assert_ne!(a, b);
        assert_eq!(i.intern(""), EMPTY);
        let p = i.finish();
        assert_eq!(p.get(a), "Daft Punk");
        assert_eq!(p.get(b), "Air");
        assert_eq!(p.get(EMPTY), "");
        assert_eq!(
            p.get(999),
            "",
            "un numéro inconnu donne la chaîne vide, sans paniquer"
        );
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn unicode_strings_are_kept_intact() {
        let mut i = Interner::new();
        let ids: Vec<_> = ["東京", "Москва", "Été", "Ñandú", "🎵"]
            .iter()
            .map(|s| i.intern(s))
            .collect();
        let p = i.finish();
        assert_eq!(p.get(ids[0]), "東京");
        assert_eq!(p.get(ids[4]), "🎵");
    }
}
