//! File de lecture : ordre de lecture (normal ou aléatoire), position courante, répétition,
//! « lire ensuite », « ajouter à la file », retrait et déplacement d'éléments.
//!
//! La file est **générique** (`T` = identifiant de morceau, chemin...) : elle ne connaît ni la
//! bibliothèque ni le moteur audio.

/// Mode de répétition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    /// Toute la file, en boucle.
    All,
    /// Le morceau courant, en boucle.
    One,
}

impl Repeat {
    /// Off → All → One → Off (le bouton du lecteur).
    pub fn cycle(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// File de lecture. `items` est dans l'ordre affiché ; la lecture suit `items` directement
/// (le mode aléatoire **réordonne** les éléments à venir, comme la plupart des lecteurs).
#[derive(Debug, Clone)]
pub struct PlayQueue<T> {
    items: Vec<T>,
    /// Position du morceau courant dans `items`.
    current: Option<usize>,
    repeat: Repeat,
    shuffle: bool,
    /// Ordre d'origine (avant aléatoire), pour revenir en ordre normal.
    original: Vec<T>,
    rng: u64,
}

impl<T: Clone + PartialEq> Default for PlayQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + PartialEq> PlayQueue<T> {
    pub fn new() -> Self {
        PlayQueue {
            items: Vec::new(),
            current: None,
            repeat: Repeat::Off,
            shuffle: false,
            original: Vec::new(),
            rng: 0x853C_49E6_748F_EA9B,
        }
    }

    /// Graine du générateur (tests déterministes ; l'appli peut passer l'heure).
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.rng = seed | 1;
        self
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }
    pub fn current(&self) -> Option<&T> {
        self.current.and_then(|i| self.items.get(i))
    }
    pub fn repeat(&self) -> Repeat {
        self.repeat
    }
    pub fn set_repeat(&mut self, r: Repeat) {
        self.repeat = r;
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Remplace la file et se place sur `start` (double-clic sur un morceau d'une liste).
    pub fn set(&mut self, items: Vec<T>, start: usize) {
        self.original = items.clone();
        self.items = items;
        self.current = if self.items.is_empty() {
            None
        } else {
            Some(start.min(self.items.len() - 1))
        };
        if self.shuffle {
            self.shuffle_upcoming();
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.original.clear();
        self.current = None;
    }

    /// Morceau qui suivra le courant, **sans** avancer (pour le préparer à l'avance : gapless).
    pub fn peek_next(&self) -> Option<&T> {
        let cur = self.current?;
        match self.repeat {
            Repeat::One => self.items.get(cur),
            Repeat::All if cur + 1 >= self.items.len() => self.items.first(),
            _ => self.items.get(cur + 1),
        }
    }

    /// Passe au morceau suivant (fin naturelle d'un morceau). `None` = fin de la file.
    pub fn advance(&mut self) -> Option<&T> {
        let cur = self.current?;
        let next = match self.repeat {
            Repeat::One => Some(cur),
            Repeat::All if cur + 1 >= self.items.len() => {
                if self.shuffle {
                    // Nouveau tour : nouvel ordre aléatoire.
                    self.current = Some(0);
                    self.reshuffle_all();
                    return self.current();
                }
                Some(0)
            }
            _ if cur + 1 < self.items.len() => Some(cur + 1),
            _ => None,
        };
        self.current = next;
        self.current()
    }

    /// Bouton « suivant » : comme `advance`, sauf que « répéter un » ne bloque pas.
    pub fn skip_next(&mut self) -> Option<&T> {
        let saved = self.repeat;
        if saved == Repeat::One {
            self.repeat = Repeat::All;
        }
        let r = self.advance().is_some();
        self.repeat = saved;
        if r { self.current() } else { None }
    }

    /// Bouton « précédent » (le moteur gère « revenir au début si > 3 s »).
    pub fn skip_previous(&mut self) -> Option<&T> {
        let cur = self.current?;
        self.current = Some(if cur == 0 {
            if self.repeat == Repeat::All {
                self.items.len() - 1
            } else {
                0
            }
        } else {
            cur - 1
        });
        self.current()
    }

    /// Se place directement sur l'élément `i` (clic dans la file affichée).
    pub fn jump_to(&mut self, i: usize) -> Option<&T> {
        if i < self.items.len() {
            self.current = Some(i);
        }
        self.current()
    }

    /// « Lire ensuite » : juste après le morceau courant.
    pub fn play_next(&mut self, item: T) {
        let at = self.current.map_or(0, |c| c + 1).min(self.items.len());
        self.items.insert(at, item.clone());
        self.original.push(item);
        if self.current.is_none() {
            self.current = Some(0);
        }
    }

    /// « Ajouter à la file » : à la fin.
    pub fn enqueue(&mut self, item: T) {
        self.items.push(item.clone());
        self.original.push(item);
        if self.current.is_none() {
            self.current = Some(0);
        }
    }

    /// Retire l'élément `i`. Retirer le morceau courant passe la position au suivant.
    pub fn remove(&mut self, i: usize) -> Option<T> {
        if i >= self.items.len() {
            return None;
        }
        let item = self.items.remove(i);
        if let Some(pos) = self.original.iter().position(|x| *x == item) {
            self.original.remove(pos);
        }
        self.current = match self.current {
            _ if self.items.is_empty() => None,
            Some(c) if i < c => Some(c - 1),
            Some(c) if i == c => Some(c.min(self.items.len() - 1)),
            other => other,
        };
        Some(item)
    }

    /// Déplace l'élément `from` à la position `to` (glisser-déposer dans la file).
    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        if let Some(c) = self.current {
            self.current = Some(if c == from {
                to
            } else if from < c && to >= c {
                c - 1
            } else if from > c && to <= c {
                c + 1
            } else {
                c
            });
        }
    }

    /// Vide la suite de la file (« tout vider » de l'écran File d'attente) : le morceau courant
    /// et ceux déjà passés restent. Renvoie le nombre d'éléments retirés. L'ordre d'origine
    /// devient l'ordre restant, pour que couper l'aléatoire ne fasse rien réapparaître.
    pub fn clear_upcoming(&mut self) -> usize {
        let keep = self.current.map_or(0, |c| c + 1).min(self.items.len());
        let removed = self.items.len() - keep;
        if removed > 0 {
            self.items.truncate(keep);
            self.original = self.items.clone();
        }
        removed
    }

    /// Active / désactive l'aléatoire. Le morceau courant reste en place ; seuls les morceaux
    /// à venir sont mélangés (ou remis dans l'ordre d'origine).
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.shuffle_upcoming();
        } else {
            let cur = self.current().cloned();
            self.items = self.original.clone();
            self.current = cur.and_then(|c| self.items.iter().position(|x| *x == c));
        }
    }

    fn next_rand(&mut self, n: usize) -> usize {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) % n.max(1) as u64) as usize
    }

    /// Fisher-Yates sur les éléments après le courant.
    fn shuffle_upcoming(&mut self) {
        let start = self.current.map_or(0, |c| c + 1);
        let n = self.items.len();
        for i in (start + 1..n).rev() {
            let j = start + self.next_rand(i - start + 1);
            self.items.swap(i, j);
        }
    }

    fn reshuffle_all(&mut self) {
        let n = self.items.len();
        for i in (1..n).rev() {
            let j = self.next_rand(i + 1);
            self.items.swap(i, j);
        }
    }

    /// Applique `f` à chaque élément (ex. : remettre à jour des identifiants après un rescan).
    /// Les éléments pour lesquels `f` renvoie `None` sont retirés.
    pub fn remap(&mut self, mut f: impl FnMut(&T) -> Option<T>) {
        let cur = self.current;
        let mut new_items = Vec::with_capacity(self.items.len());
        let mut new_cur = None;
        for (i, it) in self.items.iter().enumerate() {
            if let Some(n) = f(it) {
                if Some(i) == cur {
                    new_cur = Some(new_items.len());
                }
                new_items.push(n);
            }
        }
        self.original = self.original.iter().filter_map(&mut f).collect();
        self.items = new_items;
        self.current = new_cur.or(if self.items.is_empty() { None } else { Some(0) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(n: u32) -> PlayQueue<u32> {
        let mut q = PlayQueue::new().with_seed(42);
        q.set((0..n).collect(), 0);
        q
    }

    #[test]
    fn plays_in_order_then_stops() {
        let mut q = q(3);
        assert_eq!(q.current(), Some(&0));
        assert_eq!(q.peek_next(), Some(&1));
        assert_eq!(q.advance(), Some(&1));
        assert_eq!(q.advance(), Some(&2));
        assert_eq!(q.peek_next(), None);
        assert_eq!(q.advance(), None);
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_stays() {
        let mut q = q(2);
        q.set_repeat(Repeat::All);
        q.advance();
        assert_eq!(q.peek_next(), Some(&0));
        assert_eq!(q.advance(), Some(&0));
        q.set_repeat(Repeat::One);
        assert_eq!(q.advance(), Some(&0));
        assert_eq!(
            q.skip_next(),
            Some(&1),
            "« suivant » sort de la répétition d'un morceau"
        );
        assert_eq!(Repeat::Off.cycle().cycle().cycle(), Repeat::Off);
    }

    #[test]
    fn shuffle_keeps_current_and_is_a_permutation() {
        let mut q = q(50);
        q.advance();
        q.set_shuffle(true);
        assert_eq!(q.current(), Some(&1), "le morceau courant ne bouge pas");
        let mut sorted = q.items().to_vec();
        sorted.sort_unstable();
        assert_eq!(
            sorted,
            (0..50).collect::<Vec<_>>(),
            "permutation : rien de perdu ni de doublé"
        );
        assert_ne!(
            &q.items()[2..],
            &(2..50).collect::<Vec<_>>()[..],
            "les suivants sont mélangés"
        );
        q.set_shuffle(false);
        assert_eq!(
            q.items(),
            &(0..50).collect::<Vec<_>>()[..],
            "retour à l'ordre d'origine"
        );
        assert_eq!(q.current(), Some(&1));
    }

    #[test]
    fn play_next_enqueue_remove_and_move() {
        let mut q = q(3); // [0 1 2], courant 0
        q.play_next(9); // [0 9 1 2]
        q.enqueue(7); // [0 9 1 2 7]
        assert_eq!(q.items(), &[0, 9, 1, 2, 7]);
        assert_eq!(q.peek_next(), Some(&9));
        q.advance(); // courant 9
        q.remove(0); // [9 1 2 7], courant reste 9
        assert_eq!(q.current(), Some(&9));
        q.move_item(3, 0); // [7 9 1 2]
        assert_eq!(q.items(), &[7, 9, 1, 2]);
        assert_eq!(q.current(), Some(&9));
        q.remove(1); // on retire le courant : on passe au suivant (1)
        assert_eq!(q.current(), Some(&1));
    }

    #[test]
    fn clear_upcoming_keeps_current_and_history() {
        let mut q = q(5);
        q.jump_to(1);
        q.set_shuffle(true);
        assert_eq!(q.clear_upcoming(), 3);
        assert_eq!(q.items(), &[0, 1]);
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.peek_next(), None);
        q.set_shuffle(false);
        assert_eq!(q.items(), &[0, 1], "couper l'aléatoire ne ramène rien");
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.clear_upcoming(), 0);
        q.enqueue(9);
        assert_eq!(q.peek_next(), Some(&9));
    }

    #[test]
    fn previous_and_jump() {
        let mut q = q(3);
        assert_eq!(q.skip_previous(), Some(&0), "au début : on reste");
        q.jump_to(2);
        assert_eq!(q.skip_previous(), Some(&1));
        q.set_repeat(Repeat::All);
        q.jump_to(0);
        assert_eq!(
            q.skip_previous(),
            Some(&2),
            "répéter tout : on boucle vers la fin"
        );
    }

    #[test]
    fn remap_drops_vanished_items() {
        let mut q = q(4);
        q.jump_to(2);
        q.remap(|&x| if x == 1 { None } else { Some(x * 10) });
        assert_eq!(q.items(), &[0, 20, 30]);
        assert_eq!(q.current(), Some(&20));
    }

    #[test]
    fn empty_queue_is_safe() {
        let mut q: PlayQueue<u32> = PlayQueue::new();
        assert_eq!(q.advance(), None);
        assert_eq!(q.skip_previous(), None);
        assert_eq!(q.remove(0), None);
        q.move_item(0, 1);
        q.set_shuffle(true);
        assert!(q.is_empty());
    }
}
