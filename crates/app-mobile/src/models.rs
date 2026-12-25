//! Modèles Slint qui lisent l'index sans copie (seules les lignes visibles sont demandées).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{AlbumId, Library, TrackId};
use slint::{Model, ModelNotify, ModelTracker, SharedString};

use crate::covers_ui::{CoverUi, SMALL};
use crate::generated::TrackRow;

pub fn fmt_duration(ms: u32) -> SharedString {
    let s = ms / 1000;
    if s >= 3600 {
        slint::format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        slint::format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn or_unknown(s: &str, unknown: &str) -> SharedString {
    if s.is_empty() {
        unknown.into()
    } else {
        s.into()
    }
}

/// « 10 007 » : milliers séparés par une espace insécable, comme on l'écrit en français.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

/// « 3 titres », « 1 titre », « 10 007 titres ».
pub fn titles(n: usize) -> String {
    format!(
        "{} {}",
        thousands(n),
        if n > 1 { "titres" } else { "titre" }
    )
}

/// Liste de morceaux. `fav` : favori de chaque morceau (indexé par `TrackId`). Les pochettes
/// (petites miniatures) ne sont demandées que pour les lignes à l'écran.
pub struct TracksModel {
    pub lib: RefCell<Arc<Library>>,
    pub ids: RefCell<Vec<TrackId>>,
    pub playing: Cell<Option<TrackId>>,
    pub fav: Rc<RefCell<Vec<bool>>>,
    covers: Rc<RefCell<CoverUi>>,
    notify: ModelNotify,
}

impl TracksModel {
    pub fn new(
        lib: Arc<Library>,
        fav: Rc<RefCell<Vec<bool>>>,
        covers: Rc<RefCell<CoverUi>>,
    ) -> Self {
        TracksModel {
            lib: RefCell::new(lib),
            ids: RefCell::new(Vec::new()),
            playing: Cell::new(None),
            fav,
            covers,
            notify: ModelNotify::default(),
        }
    }

    /// La pochette d'un album vient d'arriver : ses lignes sont à redessiner.
    pub fn album_changed(&self, album: AlbumId) {
        let ids = self.ids.borrow();
        let lib = self.lib.borrow();
        for (row, id) in ids.iter().enumerate() {
            if lib.track(*id).is_some_and(|t| t.album == album) {
                self.notify.row_changed(row);
            }
        }
    }

    /// De nouvelles pochettes existent (fin de la génération des miniatures) : les lignes à
    /// l'écran les redemandent.
    pub fn covers_changed(&self) {
        self.notify.reset();
    }

    pub fn set(&self, lib: &Arc<Library>, ids: Vec<TrackId>) {
        *self.lib.borrow_mut() = lib.clone();
        *self.ids.borrow_mut() = ids;
        self.notify.reset();
    }

    pub fn id_at(&self, row: usize) -> Option<TrackId> {
        self.ids.borrow().get(row).copied()
    }

    pub fn set_playing(&self, id: Option<TrackId>) {
        let old = self.playing.replace(id);
        if old != id {
            self.refresh_ids(&[old, id].into_iter().flatten().collect::<Vec<_>>());
        }
    }

    pub fn refresh_ids(&self, targets: &[TrackId]) {
        let ids = self.ids.borrow();
        for (row, id) in ids.iter().enumerate() {
            if targets.contains(id) {
                self.notify.row_changed(row);
            }
        }
    }
}

impl Model for TracksModel {
    type Data = TrackRow;
    fn row_count(&self) -> usize {
        self.ids.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<TrackRow> {
        let id = *self.ids.borrow().get(row)?;
        let lib = self.lib.borrow();
        let t = lib.track(id)?;
        let cover = self.covers.borrow_mut().get(&lib, t.album, SMALL);
        Some(TrackRow {
            title: lib.str(t.title).into(),
            artist: or_unknown(lib.str(t.artist), "Artiste inconnu"),
            duration: fmt_duration(t.duration_ms),
            playing: self.playing.get() == Some(id),
            favorite: self.fav.borrow().get(id as usize).copied().unwrap_or(false),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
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
    fn numbers_read_like_french() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1248), "1\u{a0}248");
        assert_eq!(thousands(10_007), "10\u{a0}007");
        assert_eq!(thousands(1_234_567), "1\u{a0}234\u{a0}567");
        assert_eq!(titles(1), "1 titre");
        assert_eq!(titles(0), "0 titre");
        assert_eq!(titles(1248), "1\u{a0}248 titres");
    }
}
