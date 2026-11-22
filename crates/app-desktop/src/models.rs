//! Modèles Slint qui lisent **directement** l'index : aucune ligne n'est copiée. Slint ne
//! demande `row_data` que pour les lignes visibles (listes virtualisées).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{AlbumId, Library, TrackId};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::covers_ui::CoverUi;
use crate::generated::{AlbumCell, AlbumRow, ArtistRow, QueueRow, TrackRow};

pub fn fmt_duration(ms: u32) -> SharedString {
    let s = ms / 1000;
    if s >= 3600 {
        slint::format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        slint::format!("{}:{:02}", s / 60, s % 60)
    }
}

fn artist_or_unknown(s: &str) -> SharedString {
    if s.is_empty() {
        "Artiste inconnu".into()
    } else {
        s.into()
    }
}

fn album_or_unknown(s: &str) -> SharedString {
    if s.is_empty() {
        "Album inconnu".into()
    } else {
        s.into()
    }
}

/// État par morceau qui ne vient pas de l'index (favori, nombre d'écoutes), indexé par
/// `TrackId` et recalculé à chaque nouvel index (ces données sont rattachées aux chemins).
#[derive(Default)]
pub struct TrackState {
    pub fav: RefCell<Vec<bool>>,
    pub plays: RefCell<Vec<u32>>,
}

/// Liste de morceaux (vue Morceaux, album, artiste, recherche, playlist, favoris, récents).
pub struct TracksModel {
    pub lib: RefCell<Arc<Library>>,
    pub ids: RefCell<Vec<TrackId>>,
    pub playing: Cell<Option<TrackId>>,
    pub state: Rc<TrackState>,
    /// Lignes sélectionnées (multi-sélection Ctrl / Maj).
    pub selected: RefCell<BTreeSet<usize>>,
    notify: ModelNotify,
}

impl TracksModel {
    pub fn new(lib: Arc<Library>, state: Rc<TrackState>) -> Self {
        TracksModel {
            lib: RefCell::new(lib),
            ids: RefCell::new(Vec::new()),
            playing: Cell::new(None),
            state,
            selected: RefCell::new(BTreeSet::new()),
            notify: ModelNotify::default(),
        }
    }

    pub fn set(&self, lib: &Arc<Library>, ids: Vec<TrackId>) {
        *self.lib.borrow_mut() = lib.clone();
        *self.ids.borrow_mut() = ids;
        self.selected.borrow_mut().clear();
        self.notify.reset();
    }

    /// Nouvelle sélection : seules les lignes qui changent sont redessinées.
    pub fn set_selection(&self, new: BTreeSet<usize>) {
        let old = self.selected.replace(new);
        let new = self.selected.borrow();
        let changed: Vec<usize> = old.symmetric_difference(&new).copied().collect();
        if changed.len() > 256 {
            self.notify.reset();
        } else {
            for r in changed {
                self.notify.row_changed(r);
            }
        }
    }

    /// Redessine les lignes de ces morceaux (favori ou nombre d'écoutes modifié).
    pub fn refresh_ids(&self, targets: &[TrackId]) {
        let ids = self.ids.borrow();
        for (row, id) in ids.iter().enumerate() {
            if targets.contains(id) {
                self.notify.row_changed(row);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.ids.borrow().len()
    }

    pub fn id_at(&self, row: usize) -> Option<TrackId> {
        self.ids.borrow().get(row).copied()
    }

    /// Met à jour l'indicateur « ▶ » : seules les deux lignes concernées sont redessinées.
    pub fn set_playing(&self, id: Option<TrackId>) {
        let old = self.playing.replace(id);
        if old == id {
            return;
        }
        let ids = self.ids.borrow();
        for target in [old, id].into_iter().flatten() {
            if let Some(row) = ids.iter().position(|&x| x == target) {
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
        let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
        Some(TrackRow {
            title: lib.str(t.title).into(),
            artist: artist_or_unknown(lib.str(t.artist)),
            album: album_or_unknown(album),
            duration: fmt_duration(t.duration_ms),
            playing: self.playing.get() == Some(id),
            selected: self.selected.borrow().contains(&row),
            favorite: self
                .state
                .fav
                .borrow()
                .get(id as usize)
                .copied()
                .unwrap_or(false),
            plays: self
                .state
                .plays
                .borrow()
                .get(id as usize)
                .map_or(0, |&n| n.min(i32::MAX as u32) as i32),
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
    position: RefCell<HashMap<AlbumId, usize>>,
    covers: Rc<RefCell<CoverUi>>,
    notify: ModelNotify,
}

impl AlbumGridModel {
    pub fn new(lib: Arc<Library>, covers: Rc<RefCell<CoverUi>>) -> Self {
        AlbumGridModel {
            lib: RefCell::new(lib),
            albums: RefCell::new(Vec::new()),
            per_row: Cell::new(4),
            position: RefCell::new(HashMap::new()),
            covers,
            notify: ModelNotify::default(),
        }
    }

    pub fn set(&self, lib: &Arc<Library>, albums: Vec<AlbumId>) {
        *self.lib.borrow_mut() = lib.clone();
        *self.position.borrow_mut() = albums.iter().enumerate().map(|(i, &a)| (a, i)).collect();
        *self.albums.borrow_mut() = albums;
        self.notify.reset();
    }

    pub fn set_per_row(&self, n: usize) {
        let n = n.max(1);
        if self.per_row.replace(n) != n {
            self.notify.reset();
        }
    }

    /// Une pochette vient d'arriver : on redessine la seule ligne qui la contient.
    pub fn album_changed(&self, album: AlbumId) {
        if let Some(&i) = self.position.borrow().get(&album) {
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
                let has_source = rec.cover_track != onde_library::model::NONE
                    || rec.cover_folder != onde_library::model::NONE;
                let img = if has_source {
                    covers.get(&lib, a, 256)
                } else {
                    None
                };
                Some(AlbumCell {
                    id: a as i32,
                    title: album_or_unknown(lib.str(rec.title)),
                    artist: artist_or_unknown(lib.str(rec.artist)),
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

/// Liste des artistes.
pub struct ArtistsModel {
    pub lib: RefCell<Arc<Library>>,
    notify: ModelNotify,
}

impl ArtistsModel {
    pub fn new(lib: Arc<Library>) -> Self {
        ArtistsModel {
            lib: RefCell::new(lib),
            notify: ModelNotify::default(),
        }
    }
    pub fn set(&self, lib: &Arc<Library>) {
        *self.lib.borrow_mut() = lib.clone();
        self.notify.reset();
    }
}

impl Model for ArtistsModel {
    type Data = ArtistRow;
    fn row_count(&self) -> usize {
        self.lib.borrow().artist_count()
    }
    fn row_data(&self, row: usize) -> Option<ArtistRow> {
        let lib = self.lib.borrow();
        let &a = lib.artists_by_name().get(row)?;
        let rec = lib.artists().get(a as usize)?;
        let albums = if rec.album_count > 1 {
            "albums"
        } else {
            "album"
        };
        let tracks = if rec.track_count > 1 {
            "morceaux"
        } else {
            "morceau"
        };
        Some(ArtistRow {
            id: a as i32,
            name: artist_or_unknown(lib.str(rec.name)),
            info: slint::format!(
                "{} {albums} · {} {tracks}",
                rec.album_count,
                rec.track_count
            ),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// File d'attente affichée (copie légère des identifiants, mise à jour à chaque modification).
pub struct QueueModel {
    pub lib: RefCell<Arc<Library>>,
    pub items: RefCell<Vec<TrackId>>,
    pub current: Cell<Option<usize>>,
    notify: ModelNotify,
}

impl QueueModel {
    pub fn new(lib: Arc<Library>) -> Self {
        QueueModel {
            lib: RefCell::new(lib),
            items: RefCell::new(Vec::new()),
            current: Cell::new(None),
            notify: ModelNotify::default(),
        }
    }
    pub fn set(&self, lib: &Arc<Library>, items: &[TrackId], current: Option<usize>) {
        *self.lib.borrow_mut() = lib.clone();
        *self.items.borrow_mut() = items.to_vec();
        self.current.set(current);
        self.notify.reset();
    }
}

impl Model for QueueModel {
    type Data = QueueRow;
    fn row_count(&self) -> usize {
        self.items.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<QueueRow> {
        let id = *self.items.borrow().get(row)?;
        let lib = self.lib.borrow();
        let t = lib.track(id)?;
        Some(QueueRow {
            title: lib.str(t.title).into(),
            artist: artist_or_unknown(lib.str(t.artist)),
            duration: fmt_duration(t.duration_ms),
            current: self.current.get() == Some(row),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
