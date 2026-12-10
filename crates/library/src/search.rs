//! Recherche instantanée sur titre, artiste et album.
//!
//! Deux passes :
//! 1. **fuzzy façon fzf** (`nucleo-matcher`) : chaque mot tapé doit apparaître, lettres dans
//!    l'ordre, dans l'un des champs (« dft pnk » trouve « Daft Punk ») ;
//! 2. **fautes de frappe** : si la première passe trouve peu de résultats, on accepte une
//!    faute par mot (deux pour les mots de 8 lettres et plus) : lettre en trop, en moins,
//!    remplacée ou deux lettres inversées (« beatels » trouve « Beatles »).
//!
//! La passe 2 ne parcourt pas les morceaux mais un **index de vocabulaire** (chaque mot
//! distinct → morceaux qui le contiennent), construit une fois, au premier besoin.
//!
//! Quand la nouvelle requête prolonge la précédente (on tape une lettre de plus), la passe 1
//! ne cherche que parmi les résultats précédents. Au-delà de 16 384 candidats, elle est
//! répartie sur plusieurs cœurs.

use std::collections::HashMap;

use nucleo_matcher::pattern::{Atom, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::index::{Library, TrackSort};
use crate::model::{AlbumId, TrackId};
use crate::pool::StrId;

/// En dessous de ce nombre de résultats, on lance la passe « fautes de frappe ».
const TYPO_THRESHOLD: usize = 25;
/// Les mots plus longs ne sont pas candidats aux fautes de frappe (distance sur la pile).
const MAX_WORD: usize = 32;
/// Au-delà de ce nombre de candidats, la passe fuzzy est répartie sur plusieurs cœurs.
const PARALLEL_FROM: usize = 16_384;

/// Résultat d'une recherche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    /// Morceaux trouvés, du plus pertinent au moins pertinent.
    pub tracks: Vec<TrackId>,
    /// Vrai si des résultats viennent de la passe « fautes de frappe ».
    pub used_typos: bool,
}

pub struct Searcher {
    main: Worker,
    /// États supplémentaires pour la version parallèle (créés au premier besoin).
    workers: Vec<Worker>,
    last_query: String,
    last_results: Vec<TrackId>,
    last_used_typos: bool,
    vocab: Option<Vocabulary>,
}

impl Default for Searcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Searcher {
    pub fn new() -> Self {
        Searcher {
            main: Worker::new(),
            workers: Vec::new(),
            last_query: String::new(),
            last_results: Vec::new(),
            last_used_typos: false,
            vocab: None,
        }
    }

    /// Oublie la requête précédente et l'index de vocabulaire (à appeler si l'index change).
    pub fn reset(&mut self) {
        self.last_query.clear();
        self.last_results.clear();
        self.vocab = None;
    }

    /// Construit l'index de vocabulaire tout de suite (sinon : à la 1re faute de frappe).
    pub fn prepare(&mut self, lib: &Library) {
        if self
            .vocab
            .as_ref()
            .is_none_or(|v| v.track_count != lib.track_count())
        {
            self.vocab = Some(Vocabulary::build(lib));
        }
    }

    /// Mémoire occupée par l'index de vocabulaire (octets).
    pub fn vocabulary_bytes(&self) -> usize {
        self.vocab.as_ref().map_or(0, Vocabulary::heap_bytes)
    }

    pub fn search(&mut self, lib: &Library, query: &str) -> SearchResult {
        let q = query.trim();
        if q.is_empty() {
            self.last_query.clear();
            self.last_results.clear();
            return SearchResult {
                tracks: Vec::new(),
                used_typos: false,
            };
        }
        let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        // Rétrécissement : la requête prolonge la précédente, avec le même nombre de mots.
        let narrowing = !self.last_query.is_empty()
            && !self.last_used_typos
            && q.starts_with(self.last_query.as_str())
            && q.split_whitespace().count() == self.last_query.split_whitespace().count();
        let candidates: Vec<TrackId> = if narrowing {
            std::mem::take(&mut self.last_results)
        } else {
            lib.sorted(TrackSort::Title).to_vec()
        };

        let mut scored: Vec<(u32, TrackId)> = if candidates.len() >= PARALLEL_FROM {
            // Tranches contiguës, une par cœur : l'ordre des candidats est conservé.
            let threads = std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .clamp(2, 8);
            while self.workers.len() < threads {
                self.workers.push(Worker::new());
            }
            let chunk = candidates.len().div_ceil(threads);
            let atoms = &pattern.atoms;
            std::thread::scope(|sc| {
                let handles: Vec<_> = candidates
                    .chunks(chunk)
                    .zip(self.workers.iter_mut())
                    .map(|(part, w)| sc.spawn(move || w.run(lib, atoms, part)))
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok())
                    .flatten()
                    .collect()
            })
        } else {
            self.main.run(lib, &pattern.atoms, &candidates)
        };
        // Tri par pertinence ; à égalité, l'ordre alphabétique des candidats est conservé.
        scored.sort_by_key(|&(s, _)| std::cmp::Reverse(s));
        let mut tracks: Vec<TrackId> = scored.into_iter().map(|(_, id)| id).collect();

        let mut used_typos = false;
        let words: Vec<Vec<char>> = q
            .split_whitespace()
            .map(|w| fold(w).chars().collect())
            .collect();
        if tracks.len() < TYPO_THRESHOLD && words.iter().any(|w| w.len() >= 4) {
            self.prepare(lib);
            if let Some(v) = &self.vocab {
                let found = v.typo_tracks(&words, lib.track_count());
                let mut already = BitSet::new(lib.track_count());
                for &id in &tracks {
                    already.set(id as usize);
                }
                // Les résultats « avec faute » arrivent après les autres, dans l'ordre alphabétique.
                for &id in lib.sorted(TrackSort::Title) {
                    if found.get(id as usize) && !already.get(id as usize) {
                        tracks.push(id);
                        used_typos = true;
                    }
                }
            }
        }

        self.last_query = q.to_string();
        self.last_results = tracks.clone();
        self.last_used_typos = used_typos;
        SearchResult { tracks, used_typos }
    }
}

/// Albums et artistes trouvés par [`Searcher::search_groups`], du plus pertinent au moins
/// pertinent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupResult {
    pub albums: Vec<AlbumId>,
    /// Numéros d'artistes (positions dans [`Library::artists`]).
    pub artists: Vec<u32>,
}

impl Searcher {
    /// Albums (titre ou artiste de l'album) et artistes (nom) qui correspondent à la requête :
    /// même passe fuzzy que pour les morceaux (chaque mot doit apparaître, lettres dans
    /// l'ordre), sans la passe « fautes de frappe ». Quelques milliers de noms au plus : pas
    /// de rétrécissement ni de parallélisme.
    pub fn search_groups(&mut self, lib: &Library, query: &str) -> GroupResult {
        let q = query.trim();
        if q.is_empty() {
            return GroupResult::default();
        }
        let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        let atoms = &pattern.atoms;
        let w = &mut self.main;
        w.memo.clear();
        // Somme, sur les mots, du meilleur score parmi les champs ; `None` si un mot manque.
        let total = |w: &mut Worker, fields: &[StrId]| -> Option<u32> {
            let mut sum = 0u32;
            for (k, atom) in atoms.iter().enumerate() {
                let best = fields
                    .iter()
                    .filter_map(|&f| w.score_shared(lib, atom, k, f))
                    .max()?;
                sum += u32::from(best);
            }
            Some(sum)
        };
        // À égalité, l'ordre alphabétique est conservé (tri stable sur des listes déjà triées).
        let mut albums: Vec<(u32, AlbumId)> = lib
            .albums_by_title()
            .iter()
            .filter_map(|&a| {
                let rec = lib.album(a)?;
                Some((total(w, &[rec.title, rec.artist])?, a))
            })
            .collect();
        albums.sort_by_key(|&(s, _)| std::cmp::Reverse(s));
        let mut artists: Vec<(u32, u32)> = lib
            .artists_by_name()
            .iter()
            .filter_map(|&a| {
                let rec = lib.artists().get(a as usize)?;
                Some((total(w, &[rec.name])?, a))
            })
            .collect();
        artists.sort_by_key(|&(s, _)| std::cmp::Reverse(s));
        w.memo.clear();
        GroupResult {
            albums: albums.into_iter().map(|(_, a)| a).collect(),
            artists: artists.into_iter().map(|(_, a)| a).collect(),
        }
    }
}

/// Filtre strict d'une liste : chaque mot tapé doit figurer tel quel (sans tenir compte de la
/// casse ni des accents) dans l'un des champs. Contrairement à la recherche floue, l'ordre de
/// la liste filtrée ne change pas : c'est ce qu'on attend d'un champ « filtrer » posé
/// au-dessus d'une liste triée.
#[derive(Debug, Clone, Default)]
pub struct WordFilter {
    words: Vec<String>,
    /// Tampon réutilisé d'un champ à l'autre (pas d'allocation par morceau).
    buf: String,
}

impl WordFilter {
    pub fn new(query: &str) -> Self {
        WordFilter {
            words: query.split_whitespace().map(fold).collect(),
            buf: String::new(),
        }
    }

    /// Aucun mot : tout passe.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Vrai si chaque mot du filtre figure dans au moins un des champs.
    pub fn matches(&mut self, fields: &[&str]) -> bool {
        if self.words.is_empty() {
            return true;
        }
        // Champs mis bout à bout, séparés par un caractère qu'aucun mot ne contient.
        self.buf.clear();
        for f in fields {
            self.buf.extend(
                f.chars()
                    .map(nucleo_matcher::chars::normalize)
                    .flat_map(char::to_lowercase),
            );
            self.buf.push('\n');
        }
        self.words.iter().all(|w| self.buf.contains(w.as_str()))
    }
}

/// État de la passe fuzzy pour un thread (le `Matcher` de nucleo a un tampon de travail).
struct Worker {
    matcher: Matcher,
    buf: Vec<char>,
    /// Scores mémorisés des champs partagés (artistes, albums) pour la requête en cours :
    /// clé (n° du mot, chaîne). Les titres, presque tous uniques, ne sont pas mémorisés.
    memo: HashMap<(u16, StrId), Option<u16>>,
}

impl Worker {
    fn new() -> Self {
        Worker {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
            memo: HashMap::new(),
        }
    }

    fn score(&mut self, lib: &Library, atom: &Atom, s: StrId) -> Option<u16> {
        let text = lib.str(s);
        if text.is_empty() {
            return None;
        }
        atom.score(Utf32Str::new(text, &mut self.buf), &mut self.matcher)
    }

    fn score_shared(&mut self, lib: &Library, atom: &Atom, k: usize, s: StrId) -> Option<u16> {
        let key = (k as u16, s);
        if let Some(&r) = self.memo.get(&key) {
            return r;
        }
        let r = self.score(lib, atom, s);
        self.memo.insert(key, r);
        r
    }

    /// Passe fuzzy sur une tranche de candidats : (score, morceau) des correspondances.
    fn run(
        &mut self,
        lib: &Library,
        atoms: &[Atom],
        candidates: &[TrackId],
    ) -> Vec<(u32, TrackId)> {
        self.memo.clear();
        let mut out = Vec::new();
        for &id in candidates {
            let Some(t) = lib.track(id) else { continue };
            let album = lib.album(t.album).map_or(0, |a| a.title);
            let mut total = 0u32;
            let mut ok = true;
            for (k, atom) in atoms.iter().enumerate() {
                let mut best = self.score(lib, atom, t.title);
                for f in [t.artist, album, t.album_artist] {
                    best = best.max(self.score_shared(lib, atom, k, f));
                }
                match best {
                    Some(s) => total += u32::from(s),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                out.push((total, id));
            }
        }
        out
    }
}

/// Ensemble de morceaux sous forme de tableau de bits (100 000 morceaux = 12,5 Ko).
struct BitSet(Vec<u64>);

impl BitSet {
    fn new(n: usize) -> Self {
        BitSet(vec![0; n.div_ceil(64)])
    }
    fn full(n: usize) -> Self {
        let mut b = BitSet(vec![u64::MAX; n.div_ceil(64)]);
        if !n.is_multiple_of(64)
            && let Some(last) = b.0.last_mut()
        {
            *last = (1u64 << (n % 64)) - 1;
        }
        b
    }
    fn set(&mut self, i: usize) {
        if let Some(w) = self.0.get_mut(i / 64) {
            *w |= 1 << (i % 64);
        }
    }
    fn get(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w & (1 << (i % 64)) != 0)
    }
    fn and(&mut self, o: &BitSet) {
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            *a &= b;
        }
    }
}

/// Mots distincts (minuscules, sans accents) de titres/artistes/albums → morceaux.
struct Vocabulary {
    track_count: usize,
    /// Tous les mots, en caractères, bout à bout ; `ends[w]` = fin du mot `w`.
    chars: Vec<char>,
    ends: Vec<u32>,
    /// Morceaux de chaque mot : `postings[offsets[w]..offsets[w + 1]]`.
    offsets: Vec<u32>,
    postings: Vec<TrackId>,
}

impl Vocabulary {
    fn build(lib: &Library) -> Self {
        let mut ids: HashMap<String, u32> = HashMap::new();
        let mut words: Vec<String> = Vec::new();
        let mut pairs: Vec<(u32, TrackId)> = Vec::new();
        let mut seen_in_track: Vec<u32> = Vec::new();
        for (tid, t) in lib.tracks().iter().enumerate() {
            seen_in_track.clear();
            let album = lib.album(t.album).map_or(0, |a| a.title);
            for f in [t.title, t.artist, album] {
                // Les nombres seuls (« 2 », « 1999 ») ne sont pas candidats aux fautes de frappe.
                let parts = lib.str(f).split(|c: char| !c.is_alphanumeric());
                for w in parts.filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit())) {
                    let folded = fold(w);
                    let id = match ids.get(&folded) {
                        Some(&id) => id,
                        None => {
                            let id = words.len() as u32;
                            ids.insert(folded.clone(), id);
                            words.push(folded);
                            id
                        }
                    };
                    if !seen_in_track.contains(&id) {
                        seen_in_track.push(id);
                        pairs.push((id, tid as TrackId));
                    }
                }
            }
        }
        pairs.sort_unstable();
        let mut offsets = vec![0u32; words.len() + 1];
        for &(w, _) in &pairs {
            offsets[w as usize + 1] += 1;
        }
        for i in 0..words.len() {
            offsets[i + 1] += offsets[i];
        }
        let mut postings: Vec<TrackId> = pairs.into_iter().map(|(_, t)| t).collect();
        postings.shrink_to_fit();
        let mut chars = Vec::new();
        let mut ends = Vec::with_capacity(words.len());
        for w in &words {
            chars.extend(w.chars());
            ends.push(chars.len() as u32);
        }
        Vocabulary {
            track_count: lib.track_count(),
            chars,
            ends,
            offsets,
            postings,
        }
    }

    fn heap_bytes(&self) -> usize {
        self.chars.capacity() * 4
            + self.ends.capacity() * 4
            + self.offsets.capacity() * 4
            + self.postings.capacity() * 4
    }

    fn word(&self, w: usize) -> &[char] {
        let start = if w == 0 { 0 } else { self.ends[w - 1] as usize };
        &self.chars[start..self.ends[w] as usize]
    }

    /// Morceaux dont chaque mot de la requête correspond (à une faute près) au début d'un mot.
    fn typo_tracks(&self, query: &[Vec<char>], n_tracks: usize) -> BitSet {
        let mut result = BitSet::full(n_tracks);
        for q in query {
            let max_edits = if q.len() >= 8 {
                2
            } else if q.len() >= 4 {
                1
            } else {
                0
            };
            let mut tracks = BitSet::new(n_tracks);
            for w in 0..self.ends.len() {
                let word = self.word(w);
                let hit = if max_edits == 0 {
                    word.starts_with(q)
                } else {
                    prefix_within(q, word, max_edits)
                };
                if hit {
                    for &t in &self.postings[self.offsets[w] as usize..self.offsets[w + 1] as usize]
                    {
                        tracks.set(t as usize);
                    }
                }
            }
            result.and(&tracks);
        }
        result
    }
}

/// Vrai si `q` est à au plus `max` modifications du début de `word` (le mot peut être en
/// cours de frappe : on essaie les préfixes de longueur |q|-1, |q| et |q|+1).
fn prefix_within(q: &[char], word: &[char], max: usize) -> bool {
    if q.len() > MAX_WORD || word.len() + max < q.len() {
        return false;
    }
    let lo = q.len().saturating_sub(1);
    let hi = (q.len() + 1).min(word.len());
    (lo..=hi).any(|n| n <= word.len() && osa_distance(q, &word[..n]) <= max)
}

/// Minuscules et sans accents.
fn fold(s: &str) -> String {
    s.chars()
        .map(nucleo_matcher::chars::normalize)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Distance d'édition « optimal string alignment » (insertion, suppression, substitution,
/// transposition de deux lettres voisines), calculée sur la pile : aucune allocation.
fn osa_distance(a: &[char], b: &[char]) -> usize {
    const N: usize = MAX_WORD + 2;
    let (n, m) = (a.len().min(MAX_WORD + 1), b.len().min(MAX_WORD + 1));
    let mut d = [[0u8; N]; N];
    for (i, row) in d.iter_mut().enumerate().take(n + 1) {
        row[0] = i as u8;
    }
    for (j, cell) in d[0].iter_mut().enumerate().take(m + 1) {
        *cell = j as u8;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = u8::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    usize::from(d[n][m])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn osa_counts_typos() {
        assert_eq!(osa_distance(&c("beatles"), &c("beatles")), 0);
        assert_eq!(
            osa_distance(&c("beatels"), &c("beatles")),
            1,
            "transposition"
        );
        assert_eq!(
            osa_distance(&c("beetles"), &c("beatles")),
            1,
            "substitution"
        );
        assert_eq!(
            osa_distance(&c("beatls"), &c("beatles")),
            1,
            "lettre manquante"
        );
        assert_eq!(osa_distance(&c("radiohed"), &c("radiohead")), 1);
    }

    #[test]
    fn prefix_typos_while_typing() {
        assert!(
            prefix_within(&c("beatel"), &c("beatles"), 1),
            "faute + mot pas fini"
        );
        assert!(prefix_within(&c("radoi"), &c("radiohead"), 1));
        assert!(!prefix_within(&c("zzzz"), &c("radiohead"), 1));
    }

    #[test]
    fn fold_removes_case_and_accents() {
        assert_eq!(fold("Éléphant Café"), "elephant cafe");
    }

    #[test]
    fn word_filter_ignores_case_and_accents() {
        let mut f = WordFilter::new("  ELE cafe ");
        assert!(!f.is_empty());
        assert!(f.matches(&["Éléphant", "Au Café"]));
        assert!(f.matches(&["le café des éléphants"]));
        // Chaque mot doit figurer ; un mot ne peut pas être à cheval sur deux champs.
        assert!(!f.matches(&["Éléphant"]));
        assert!(!WordFilter::new("phantau").matches(&["Éléphant", "Au Café"]));
        assert!(WordFilter::new("   ").is_empty());
        assert!(WordFilter::new("").matches(&["n'importe quoi"]));
    }

    #[test]
    fn groups_match_album_and_artist_names() {
        let lib = crate::index::synthetic(200);
        let mut s = Searcher::new();
        assert_eq!(s.search_groups(&lib, "  "), GroupResult::default());
        // Le nom exact d'un artiste le retrouve.
        let artist = lib.artists_by_name()[0];
        let name = lib.str(lib.artists()[artist as usize].name).to_string();
        let r = s.search_groups(&lib, &name);
        assert!(
            r.artists.contains(&artist),
            "artiste « {name} » introuvable"
        );
        // Le titre exact d'un album le retrouve.
        let album = lib.albums_by_title()[0];
        let title = lib.str(lib.albums()[album as usize].title).to_string();
        let r = s.search_groups(&lib, &title);
        assert!(r.albums.contains(&album), "album « {title} » introuvable");
        // Une suite de lettres absente de tous les noms ne trouve rien.
        let r = s.search_groups(&lib, "qzxjqzxj");
        assert!(r.albums.is_empty() && r.artists.is_empty());
    }

    #[test]
    fn bitset_full_has_exact_length() {
        let b = BitSet::full(70);
        assert!(b.get(69));
        assert!(!b.get(70));
    }
}
