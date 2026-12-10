//! Modèles Slint qui lisent l'index sans copie (seules les lignes visibles sont demandées).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{AlbumId, Library, TrackId};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::covers_ui::{CoverUi, SMALL};
use crate::generated::{AlbumCell, AlbumRow, TrackRow};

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

/// Grille d'albums : chaque ligne de la liste contient `per_row` albums.
pub struct AlbumGridModel {
    pub lib: RefCell<Arc<Library>>,
    pub albums: RefCell<Vec<AlbumId>>,
    pub per_row: Cell<usize>,
    covers: Rc<RefCell<CoverUi>>,
    notify: ModelNotify,
}

impl AlbumGridModel {
    pub fn new(lib: Arc<Library>, covers: Rc<RefCell<CoverUi>>) -> Self {
        AlbumGridModel {
            lib: RefCell::new(lib),
            albums: RefCell::new(Vec::new()),
            per_row: Cell::new(2),
            covers,
            notify: ModelNotify::default(),
        }
    }

    pub fn set(&self, lib: &Arc<Library>, albums: Vec<AlbumId>) {
        *self.lib.borrow_mut() = lib.clone();
        *self.albums.borrow_mut() = albums;
        self.notify.reset();
    }

    pub fn album_changed(&self, album: AlbumId) {
        if let Some(i) = self.albums.borrow().iter().position(|&a| a == album) {
            self.notify.row_changed(i / self.per_row.get());
        }
    }

    pub fn reset(&self) {
        self.notify.reset();
    }
}

impl Model for AlbumGridModel {
    type Data = AlbumRow;
    fn row_count(&self) -> usize {
        self.albums.borrow().len().div_ceil(self.per_row.get())
    }
    fn row_data(&self, row: usize) -> Option<AlbumRow> {
        let per = self.per_row.get();
        let albums = self.albums.borrow();
        let lib = self.lib.borrow();
        let start = row * per;
        let slice = albums.get(start..(start + per).min(albums.len()))?;
        let mut covers = self.covers.borrow_mut();
        let cells: Vec<AlbumCell> = slice
            .iter()
            .filter_map(|&a| {
                let rec = lib.album(a)?;
                let img = covers.get(&lib, a, 256);
                Some(AlbumCell {
                    id: a as i32,
                    title: or_unknown(lib.str(rec.title), "Titres divers"),
                    artist: or_unknown(lib.str(rec.artist), "Artiste inconnu"),
                    has_cover: img.is_some(),
                    cover: img.unwrap_or_default(),
                })
            })
            .collect();
        Some(AlbumRow {
            cells: ModelRc::new(VecModel::from(cells)),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
