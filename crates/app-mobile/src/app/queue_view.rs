//! Écran « File d'attente » : le morceau en cours puis la suite de la file, que l'on peut
//! réordonner, alléger ou vider. Sous-module de `app` : il agit sur l'état de l'appli
//! ([`App`]) sans élargir ce que `app.rs` expose.
//!
//! Le modèle ne garde que les identifiants des morceaux à suivre (4 octets chacun), et
//! seulement pendant que l'écran est ouvert ; les textes ne sont fabriqués que pour les
//! lignes visibles. À chaque changement de la file, seules les lignes touchées sont
//! signalées à l'interface (retrait, déplacement), pour qu'elle ne reconstruise pas tout.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{Library, TrackId};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker};

use super::{App, with_app};
use crate::generated::{MobileWindow, QueueRow, QueueState};
use crate::models::{fmt_duration, or_unknown};

/// Au-delà de ce nombre de lignes modifiées d'un coup (aléatoire activé...), la liste est
/// simplement rechargée.
const MAX_ROW_UPDATES: usize = 64;

/// État de l'écran, rangé dans [`App`].
pub(super) struct QueueView {
    open: bool,
    model: Rc<UpcomingModel>,
}

impl QueueView {
    /// Crée le modèle, le donne à l'interface et branche les actions de l'écran.
    pub(super) fn new(ui: &MobileWindow, lib: Arc<Library>) -> QueueView {
        let model = Rc::new(UpcomingModel {
            lib: RefCell::new(lib),
            ids: RefCell::new(Vec::new()),
            notify: ModelNotify::default(),
        });
        ui.set_queue_rows(ModelRc::from(model.clone()));
        let queue = ui.global::<QueueState>();
        queue.on_show(|open| with_app(|a| a.queue_show(open)));
        queue.on_play(|row| with_app(|a| a.queue_play(row.max(0) as usize)));
        queue.on_remove(|row, id| {
            with_app(|a| a.queue_remove(row.max(0) as usize, id.max(0) as TrackId))
        });
        queue.on_move(|from, to| {
            with_app(|a| a.queue_move(from.max(0) as usize, to.max(0) as usize))
        });
        queue.on_clear(|| with_app(|a| a.queue_clear()));
        QueueView { open: false, model }
    }
}

impl App {
    /// Ouvre ou referme l'écran. La liste n'est remplie que pendant qu'il est ouvert.
    pub fn queue_show(&mut self, open: bool) {
        self.queue_view.open = open;
        if open {
            self.refresh_queue_view();
        }
        if let Some(ui) = self.ui() {
            ui.set_queue_open(open);
        }
        if !open {
            self.queue_view.model.clear();
        }
    }

    /// À appeler après tout changement de la file ou du morceau en cours.
    pub(super) fn refresh_queue_view(&self) {
        if self.queue_view.open {
            self.queue_view.model.sync(&self.lib, self.upcoming());
        }
    }

    /// Position dans la file du premier morceau « à suivre ».
    fn upcoming_start(&self) -> usize {
        self.queue.current_index().map_or(0, |c| c + 1)
    }

    fn upcoming(&self) -> &[TrackId] {
        self.queue
            .items()
            .get(self.upcoming_start()..)
            .unwrap_or(&[])
    }

    /// Après une retouche de la file : le lecteur reçoit le nouveau morceau suivant, et les
    /// repères du geste « lire ensuite » (des positions dans la file) ne valent plus.
    fn queue_edited(&mut self) {
        self.queued_next = None;
        self.sync_next();
        self.refresh_queue_view();
    }

    /// Toucher une ligne : ce morceau démarre tout de suite, la suite reste en place.
    pub fn queue_play(&mut self, row: usize) {
        let index = self.upcoming_start() + row;
        if index < self.queue.len() {
            self.queue.jump_to(index);
            self.queued_next = None;
            self.start_current();
        }
    }

    /// Balayage d'une ligne vers la gauche : le morceau quitte la file. `id` est le morceau
    /// que la ligne affichait : si la file a avancé entre-temps (fin de morceau pendant que
    /// la ligne sortait de l'écran), on le retrouve au lieu d'en retirer un autre.
    pub fn queue_remove(&mut self, row: usize, id: TrackId) {
        let start = self.upcoming_start();
        let upcoming = self.upcoming();
        let found = if upcoming.get(row) == Some(&id) {
            Some(row)
        } else {
            upcoming.iter().position(|&x| x == id)
        };
        if let Some(row) = found {
            self.queue.remove(start + row);
            self.queue_edited();
        }
    }

    /// Glisser-déposer : la ligne `from` prend la place `to` (positions dans « à suivre »).
    pub fn queue_move(&mut self, from: usize, to: usize) {
        let start = self.upcoming_start();
        let count = self.upcoming().len();
        if from < count && to < count && from != to {
            self.queue.move_item(start + from, start + to);
            self.queue_edited();
        }
    }

    /// « Tout vider » : plus rien à suivre, le morceau en cours continue.
    pub fn queue_clear(&mut self) {
        if self.queue.clear_upcoming() > 0 {
            self.queue_edited();
        }
    }
}

/// Plus petite retouche qui fait passer de l'ancienne suite à la nouvelle.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    Same,
    /// Même longueur : seules les lignes `first..=last` ont changé (déplacement).
    Rows(usize, usize),
    /// Une ligne en moins, à cette position (retrait, ou morceau suivant qui démarre).
    Removed(usize),
    /// Une ligne en plus, à cette position (« lire ensuite »).
    Inserted(usize),
    /// Autre chose : tout recharger.
    Reset,
}

fn diff(old: &[TrackId], new: &[TrackId]) -> Change {
    // Longueur du début commun.
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if old.len() == new.len() {
        if head == old.len() {
            return Change::Same;
        }
        let tail = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let last = old.len() - tail - 1;
        if last - head < MAX_ROW_UPDATES {
            Change::Rows(head, last)
        } else {
            Change::Reset
        }
    } else if old.len() == new.len() + 1 && old[head + 1..] == new[head..] {
        Change::Removed(head)
    } else if new.len() == old.len() + 1 && new[head + 1..] == old[head..] {
        Change::Inserted(head)
    } else {
        Change::Reset
    }
}

/// Les morceaux à suivre. Lit l'index de la bibliothèque sans copie des textes.
struct UpcomingModel {
    lib: RefCell<Arc<Library>>,
    ids: RefCell<Vec<TrackId>>,
    notify: ModelNotify,
}

impl UpcomingModel {
    /// Aligne le modèle sur la suite de la file, en ne signalant que ce qui a changé.
    fn sync(&self, lib: &Arc<Library>, upcoming: &[TrackId]) {
        let same_lib = Arc::ptr_eq(&self.lib.borrow(), lib);
        let change = if same_lib {
            diff(&self.ids.borrow(), upcoming)
        } else {
            *self.lib.borrow_mut() = lib.clone();
            Change::Reset
        };
        if change == Change::Same {
            return;
        }
        {
            // L'emprunt est rendu avant de prévenir l'interface, qui relit le modèle.
            let mut ids = self.ids.borrow_mut();
            ids.clear();
            ids.extend_from_slice(upcoming);
        }
        match change {
            Change::Same => {}
            Change::Rows(first, last) => {
                for row in first..=last {
                    self.notify.row_changed(row);
                }
            }
            Change::Removed(row) => self.notify.row_removed(row, 1),
            Change::Inserted(row) => self.notify.row_added(row, 1),
            Change::Reset => self.notify.reset(),
        }
    }

    /// Écran refermé : la mémoire de la liste est rendue.
    fn clear(&self) {
        let was_empty = self.ids.borrow().is_empty();
        *self.ids.borrow_mut() = Vec::new();
        if !was_empty {
            self.notify.reset();
        }
    }
}

impl Model for UpcomingModel {
    type Data = QueueRow;
    fn row_count(&self) -> usize {
        self.ids.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<QueueRow> {
        let id = *self.ids.borrow().get(row)?;
        let lib = self.lib.borrow();
        let t = lib.track(id)?;
        Some(QueueRow {
            id: id as i32,
            title: lib.str(t.title).into(),
            artist: or_unknown(lib.str(t.artist), "Artiste inconnu"),
            duration: fmt_duration(t.duration_ms),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_finds_the_smallest_change() {
        assert_eq!(diff(&[1, 2, 3], &[1, 2, 3]), Change::Same);
        assert_eq!(diff(&[], &[]), Change::Same);
        // Le morceau suivant démarre : la première ligne s'en va.
        assert_eq!(diff(&[1, 2, 3], &[2, 3]), Change::Removed(0));
        assert_eq!(diff(&[1, 2, 3], &[1, 3]), Change::Removed(1));
        assert_eq!(diff(&[1, 2, 3], &[1, 2]), Change::Removed(2));
        assert_eq!(diff(&[1], &[]), Change::Removed(0));
        // Doublons : la première position possible convient.
        assert_eq!(diff(&[7, 7, 7], &[7, 7]), Change::Removed(2));
        // « Lire ensuite ».
        assert_eq!(diff(&[1, 2], &[9, 1, 2]), Change::Inserted(0));
        assert_eq!(diff(&[], &[4]), Change::Inserted(0));
        // Déplacement de la ligne 0 à la position 2 : trois lignes à redessiner.
        assert_eq!(diff(&[1, 2, 3, 4], &[2, 3, 1, 4]), Change::Rows(0, 2));
        assert_eq!(diff(&[1, 2, 3, 4], &[1, 2, 4, 3]), Change::Rows(2, 3));
        // « Tout vider », nouvelle file.
        assert_eq!(diff(&[1, 2, 3], &[]), Change::Reset);
        assert_eq!(diff(&[1, 2, 3], &[4, 5, 6, 7, 8]), Change::Reset);
    }

    #[test]
    fn big_reorder_reloads_the_list() {
        let old: Vec<TrackId> = (0..500).collect();
        let new: Vec<TrackId> = (0..500).rev().collect();
        assert_eq!(diff(&old, &new), Change::Reset);
    }
}
