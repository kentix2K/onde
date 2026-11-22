//! Favoris, écoutes et playlists échangés pendant une synchronisation.
//!
//! - Le téléphone envoie ce qui a changé chez lui depuis la dernière synchronisation
//!   ([`PhoneChanges`] : favoris ajoutés / retirés, écoutes à ajouter).
//! - Le PC les applique, puis renvoie l'état de référence ([`PcState`] : tous les favoris et
//!   toutes les playlists, en clés de fichiers). Le téléphone remplace les siens.
//!
//! Le PC est donc la référence ; en cas de conflit (même morceau modifié des deux côtés),
//! le dernier changement du téléphone l'emporte.

use crate::is_key;
use crate::wire::{escape, unescape};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneChanges {
    /// (clé, ajouté ?) dans l'ordre où ils ont eu lieu.
    pub favorites: Vec<(String, bool)>,
    /// (clé, nombre d'écoutes à ajouter, dernière écoute en secondes Unix).
    pub plays: Vec<(String, u32, u64)>,
}

impl PhoneChanges {
    pub fn is_empty(&self) -> bool {
        self.favorites.is_empty() && self.plays.is_empty()
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for (k, on) in &self.favorites {
            s.push_str(&format!("{} {k}\n", if *on { "fav+" } else { "fav-" }));
        }
        for (k, n, last) in &self.plays {
            s.push_str(&format!("play {k} {n} {last}\n"));
        }
        s
    }

    pub fn from_text(text: &str) -> PhoneChanges {
        let mut c = PhoneChanges::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            match f.as_slice() {
                ["fav+", k] if is_key(k) => c.favorites.push(((*k).to_string(), true)),
                ["fav-", k] if is_key(k) => c.favorites.push(((*k).to_string(), false)),
                ["play", k, n, last] if is_key(k) => {
                    if let (Ok(n), Ok(last)) = (n.parse(), last.parse()) {
                        c.plays.push(((*k).to_string(), n, last));
                    }
                }
                _ => {}
            }
        }
        c
    }

    /// Ajoute un changement de favori (le dernier pour une même clé l'emporte).
    pub fn favorite(&mut self, key: &str, on: bool) {
        self.favorites.retain(|(k, _)| k != key);
        self.favorites.push((key.to_string(), on));
    }

    pub fn play(&mut self, key: &str, when: u64) {
        if let Some(e) = self.plays.iter_mut().find(|(k, _, _)| k == key) {
            e.1 = e.1.saturating_add(1);
            e.2 = e.2.max(when);
        } else {
            self.plays.push((key.to_string(), 1, when));
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PcState {
    /// Favoris (clés), dans l'ordre d'ajout.
    pub favorites: Vec<String>,
    /// Playlists : (identifiant, nom, clés des morceaux).
    pub playlists: Vec<(u64, String, Vec<String>)>,
}

impl PcState {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for k in &self.favorites {
            s.push_str(&format!("fav {k}\n"));
        }
        for (id, name, items) in &self.playlists {
            s.push_str(&format!("pl {id}\t{}\n", escape(name)));
            for k in items {
                s.push_str(&format!("it {k}\n"));
            }
        }
        s
    }

    pub fn from_text(text: &str) -> PcState {
        let mut st = PcState::default();
        for line in text.lines() {
            if let Some(k) = line.strip_prefix("fav ") {
                if is_key(k) {
                    st.favorites.push(k.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("pl ") {
                if let Some((id, name)) = rest.split_once('\t')
                    && let Ok(id) = id.parse()
                {
                    st.playlists.push((id, unescape(name), Vec::new()));
                }
            } else if let Some(k) = line.strip_prefix("it ")
                && is_key(k)
                && let Some(p) = st.playlists.last_mut()
            {
                p.2.push(k.to_string());
            }
        }
        st
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut c = PhoneChanges::default();
        c.favorite("0000000000000001", true);
        c.favorite("0000000000000002", true);
        c.favorite("0000000000000001", false);
        c.play("0000000000000003", 10);
        c.play("0000000000000003", 20);
        assert_eq!(c.favorites.len(), 2);
        assert_eq!(c.plays, vec![("0000000000000003".into(), 2, 20)]);
        assert_eq!(PhoneChanges::from_text(&c.to_text()), c);

        let st = PcState {
            favorites: vec!["00000000000000aa".into()],
            playlists: vec![
                (3, "Soirée\tchill".into(), vec!["00000000000000aa".into()]),
                (7, "Vide".into(), vec![]),
            ],
        };
        assert_eq!(PcState::from_text(&st.to_text()), st);
    }
}
