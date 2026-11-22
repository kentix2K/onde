//! Playlists, favoris et compteur d'écoutes.
//!
//! Tout est rattaché au **chemin du fichier** (et non au numéro de morceau de l'index, qui
//! change à chaque rescan) : une playlist survit à un rescan, à un déplacement de la base,
//! et un morceau absent (disque débranché) reste dans la playlist et réapparaît ensuite.

use std::collections::{HashMap, HashSet};

/// Une playlist : nom + chemins de fichiers, dans l'ordre (doublons autorisés).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playlist {
    /// Identifiant stable (nom du fichier de sauvegarde).
    pub id: u64,
    pub name: String,
    pub items: Vec<String>,
}

impl Playlist {
    /// Insère des chemins à la position `at` (à la fin si `None` ou au-delà).
    pub fn add(&mut self, paths: impl IntoIterator<Item = String>, at: Option<usize>) {
        let at = at.unwrap_or(self.items.len()).min(self.items.len());
        let tail = self.items.split_off(at);
        self.items.extend(paths);
        self.items.extend(tail);
    }

    /// Retire les éléments d'indices `idx` (indices hors limites ignorés).
    pub fn remove_indices(&mut self, idx: &[usize]) {
        let drop: HashSet<usize> = idx.iter().copied().collect();
        let mut i = 0;
        self.items.retain(|_| {
            let keep = !drop.contains(&i);
            i += 1;
            keep
        });
    }

    /// Déplace un bloc d'éléments (une sélection, pas forcément contiguë) pour l'insérer
    /// **avant** l'élément qui était à l'indice `to` (`to = len` : à la fin). L'ordre relatif
    /// des éléments déplacés est conservé. Renvoie leurs nouveaux indices.
    pub fn move_indices(&mut self, idx: &[usize], to: usize) -> Vec<usize> {
        let mut sel: Vec<usize> = idx
            .iter()
            .copied()
            .filter(|&i| i < self.items.len())
            .collect();
        sel.sort_unstable();
        sel.dedup();
        if sel.is_empty() {
            return Vec::new();
        }
        let to = to.min(self.items.len());
        // Position d'insertion une fois les éléments déplacés retirés.
        let insert_at = to - sel.iter().filter(|&&i| i < to).count();
        let set: HashSet<usize> = sel.iter().copied().collect();
        let mut moved = Vec::with_capacity(sel.len());
        let mut rest = Vec::with_capacity(self.items.len() - sel.len());
        for (i, item) in std::mem::take(&mut self.items).into_iter().enumerate() {
            if set.contains(&i) {
                moved.push(item);
            } else {
                rest.push(item);
            }
        }
        let n = moved.len();
        let tail = rest.split_off(insert_at);
        rest.extend(moved);
        rest.extend(tail);
        self.items = rest;
        (insert_at..insert_at + n).collect()
    }

    /// Remplace des chemins (fichier renommé ou déplacé), par exemple après une
    /// réorganisation de la musique.
    pub fn replace_path(&mut self, old: &str, new: &str) {
        for p in &mut self.items {
            if p == old {
                *p = new.to_string();
            }
        }
    }
}

/// Toutes les playlists de l'utilisateur.
#[derive(Debug, Clone, Default)]
pub struct Playlists {
    lists: Vec<Playlist>,
    next_id: u64,
}

impl Playlists {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconstruit l'ensemble à partir de playlists chargées (identifiants conservés).
    pub fn from_vec(lists: Vec<Playlist>) -> Self {
        let next_id = lists.iter().map(|p| p.id + 1).max().unwrap_or(1).max(1);
        let mut p = Playlists { lists, next_id };
        p.sort();
        p
    }

    /// Ordre d'affichage : par nom, sans tenir compte de la casse.
    fn sort(&mut self) {
        self.lists
            .sort_by_cached_key(|p| (p.name.to_lowercase(), p.id));
    }

    pub fn all(&self) -> &[Playlist] {
        &self.lists
    }

    pub fn get(&self, id: u64) -> Option<&Playlist> {
        self.lists.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Playlist> {
        self.lists.iter_mut().find(|p| p.id == id)
    }

    /// Un nom libre : `base`, sinon `base 2`, `base 3`...
    pub fn unique_name(&self, base: &str) -> String {
        let taken = |n: &str| self.lists.iter().any(|p| p.name.eq_ignore_ascii_case(n));
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|i| format!("{base} {i}"))
            .find(|n| !taken(n))
            .unwrap_or_else(|| base.to_string())
    }

    /// Crée une playlist (nom rendu unique) et renvoie son identifiant.
    pub fn create(&mut self, name: &str, items: Vec<String>) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let name = self.unique_name(clean_name(name).as_str());
        self.lists.push(Playlist { id, name, items });
        self.sort();
        id
    }

    /// Renomme ; renvoie `false` si le nom est vide ou la playlist inconnue.
    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        let name = clean_name(name);
        if name.is_empty() {
            return false;
        }
        let others_taken = self
            .lists
            .iter()
            .any(|p| p.id != id && p.name.eq_ignore_ascii_case(&name));
        let name = if others_taken {
            self.unique_name(&name)
        } else {
            name
        };
        match self.get_mut(id) {
            Some(p) => {
                p.name = name;
                self.sort();
                true
            }
            None => false,
        }
    }

    pub fn delete(&mut self, id: u64) -> Option<Playlist> {
        let i = self.lists.iter().position(|p| p.id == id)?;
        Some(self.lists.remove(i))
    }
}

/// Nom de playlist sur une ligne, sans espaces superflus.
fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Favoris : ensemble ordonné de chemins (ordre d'ajout).
#[derive(Debug, Clone, Default)]
pub struct Favorites {
    items: Vec<String>,
    set: HashSet<String>,
}

impl Favorites {
    pub fn from_vec(items: Vec<String>) -> Self {
        let mut f = Favorites::default();
        for p in items {
            f.add(p);
        }
        f
    }
    pub fn items(&self) -> &[String] {
        &self.items
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn contains(&self, path: &str) -> bool {
        self.set.contains(path)
    }
    /// Ajoute (sans doublon) ; renvoie `true` si le chemin est nouveau.
    pub fn add(&mut self, path: String) -> bool {
        if self.set.insert(path.clone()) {
            self.items.push(path);
            true
        } else {
            false
        }
    }
    pub fn remove(&mut self, path: &str) -> bool {
        if self.set.remove(path) {
            self.items.retain(|p| p != path);
            true
        } else {
            false
        }
    }
    /// Remplace un chemin par un autre en gardant sa place (sans créer de doublon).
    pub fn replace_path(&mut self, old: &str, new: &str) -> bool {
        if !self.set.remove(old) {
            return false;
        }
        if self.set.contains(new) {
            self.items.retain(|p| p != old);
        } else {
            self.set.insert(new.to_string());
            for p in &mut self.items {
                if p == old {
                    *p = new.to_string();
                }
            }
        }
        true
    }

    /// Bascule ; renvoie le nouvel état.
    pub fn toggle(&mut self, path: &str) -> bool {
        if self.remove(path) {
            false
        } else {
            self.add(path.to_string());
            true
        }
    }
}

/// Nombre d'écoutes et dernière écoute (secondes Unix) de chaque fichier.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayCounts {
    map: HashMap<String, (u32, u64)>,
}

impl PlayCounts {
    pub fn get(&self, path: &str) -> u32 {
        self.map.get(path).map_or(0, |e| e.0)
    }
    pub fn last_played(&self, path: &str) -> Option<u64> {
        self.map.get(path).map(|e| e.1)
    }
    pub fn increment(&mut self, path: &str, now: u64) -> u32 {
        let e = self.map.entry(path.to_string()).or_insert((0, now));
        e.0 = e.0.saturating_add(1);
        e.1 = now;
        e.0
    }
    /// Reporte les écoutes de `old` sur `new` (cumulées) ; renvoie `true` si `old` existait.
    pub fn merge_into(&mut self, old: &str, new: &str) -> bool {
        let Some((c, l)) = self.map.remove(old) else {
            return false;
        };
        let e = self.map.entry(new.to_string()).or_insert((0, l));
        e.0 = e.0.saturating_add(c);
        e.1 = e.1.max(l);
        true
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.map.iter().map(|(p, e)| (p.as_str(), e.0))
    }

    /// Texte « nombre \t dernière écoute \t chemin », une ligne par fichier (trié par chemin :
    /// le fichier ne change pas d'une sauvegarde à l'autre sans raison).
    pub fn to_text(&self) -> String {
        let mut rows: Vec<(&String, &(u32, u64))> = self.map.iter().collect();
        rows.sort_by(|a, b| a.0.cmp(b.0));
        let mut s = String::with_capacity(rows.len() * 64);
        for (path, (count, last)) in rows {
            s.push_str(&format!("{count}\t{last}\t{path}\n"));
        }
        s
    }

    /// Lecture tolérante : une ligne illisible est ignorée.
    pub fn from_text(text: &str) -> Self {
        let mut map = HashMap::new();
        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(c), Some(l), Some(p)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(c), Ok(l)) = (c.parse::<u32>(), l.parse::<u64>())
                && !p.is_empty()
            {
                map.insert(p.to_string(), (c, l));
            }
        }
        PlayCounts { map }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pl(items: &[&str]) -> Playlist {
        Playlist {
            id: 1,
            name: "t".into(),
            items: items.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn names(p: &Playlist) -> String {
        p.items.join("")
    }

    #[test]
    fn add_remove_and_move_blocks() {
        let mut p = pl(&["a", "b", "c", "d", "e"]);
        p.add(vec!["x".into(), "y".into()], Some(1));
        assert_eq!(names(&p), "axybcde");
        p.remove_indices(&[1, 2, 99]);
        assert_eq!(names(&p), "abcde");
        // Sélection non contiguë (b, d) déplacée en tête.
        assert_eq!(p.move_indices(&[3, 1], 0), vec![0, 1]);
        assert_eq!(names(&p), "bdace");
        // Déplacée vers le bas : insérée avant l'élément d'indice 5 (= fin).
        assert_eq!(p.move_indices(&[0, 1], 5), vec![3, 4]);
        assert_eq!(names(&p), "acebd");
        // Bloc (b, d) inséré avant « e » (indice 2 de « a c e b d »).
        assert_eq!(p.move_indices(&[3, 4], 2), vec![2, 3]);
        assert_eq!(names(&p), "acbde");
        // Déplacement sur place : rien ne change.
        assert_eq!(p.move_indices(&[2], 2), vec![2]);
        assert_eq!(names(&p), "acbde");
        assert!(p.move_indices(&[42], 0).is_empty());
    }

    #[test]
    fn playlists_crud_unique_names_and_order() {
        let mut all = Playlists::new();
        let a = all.create("  Rock   du   soir ", vec![]);
        let b = all.create("rock du soir", vec!["x".into()]);
        let c = all.create("Ambient", vec![]);
        assert_eq!(all.get(a).unwrap().name, "Rock du soir");
        assert_eq!(all.get(b).unwrap().name, "rock du soir 2");
        let order: Vec<u64> = all.all().iter().map(|p| p.id).collect();
        assert_eq!(order, vec![c, a, b]);
        assert!(all.rename(c, "Zen"));
        assert!(!all.rename(c, "   "));
        assert!(all.rename(a, "ZEN")); // pris par c : rendu unique
        assert_eq!(all.get(a).unwrap().name, "ZEN 2");
        assert!(all.delete(b).is_some());
        assert!(all.get(b).is_none());
        // Les identifiants ne sont jamais réutilisés.
        let d = all.create("Nouvelle", vec![]);
        assert!(d > c);
        let again = Playlists::from_vec(all.all().to_vec());
        assert!(again.clone().create("x", vec![]) > d);
    }

    #[test]
    fn favorites_keep_order_without_duplicates() {
        let mut f = Favorites::default();
        assert!(f.add("b".into()));
        assert!(f.add("a".into()));
        assert!(!f.add("b".into()));
        assert!(!f.toggle("b"));
        assert!(f.toggle("c"));
        assert_eq!(f.items(), ["a", "c"]);
        assert!(f.contains("c") && !f.contains("b"));
        assert!(f.replace_path("a", "z"));
        assert_eq!(f.items(), ["z", "c"]);
        assert!(f.replace_path("z", "c")); // déjà présent : pas de doublon
        assert_eq!(f.items(), ["c"]);
        assert!(!f.replace_path("absent", "x"));
    }

    #[test]
    fn play_counts_round_trip() {
        let mut c = PlayCounts::default();
        c.increment("C:\\m\\a.flac", 10);
        c.increment("C:\\m\\a.flac", 20);
        c.increment("/home/x/b c.mp3", 30);
        assert_eq!(c.get("C:\\m\\a.flac"), 2);
        assert_eq!(c.last_played("C:\\m\\a.flac"), Some(20));
        let text = c.to_text();
        assert_eq!(PlayCounts::from_text(&text), c);
        let tolerant = PlayCounts::from_text("x\ty\tz\n3\t4\n5\t6\t/ok\n");
        assert_eq!(tolerant.get("/ok"), 5);
        assert!(c.merge_into("C:\\m\\a.flac", "/home/x/b c.mp3"));
        assert_eq!(c.get("/home/x/b c.mp3"), 3);
        assert_eq!(c.last_played("/home/x/b c.mp3"), Some(30));
        assert_eq!(c.get("C:\\m\\a.flac"), 0);
    }
}
