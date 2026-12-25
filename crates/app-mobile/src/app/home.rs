//! Accueil : le morceau en cours en grande carte, les favoris et trois playlists, le carrousel
//! « Écoutés récemment » (albums des dernières écoutes, d'après `plays.tsv`), le carrousel
//! « Ajoutés récemment » (albums arrivés le plus récemment sur l'appareil, calculés par le
//! thread `onde-browse`). Sous-module de `app` : il agit sur l'état de l'appli ([`App`]).
//!
//! Aucun timer : tout est remis à jour quand on arrive sur l'Accueil, quand l'appli revient au
//! premier plan, et quand une écoute est comptée.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use onde_appdata::userdata;
use onde_library::{AlbumId, Library, TrackId};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker};

use super::nav::{Detail, Tab};
use super::{App, now_secs, with_app};
use crate::art;
use crate::collections::CollectionsModel;
use crate::covers_ui::{CoverUi, LARGE, MEDIUM, SMALL, Subject};
use crate::generated::{Activity, AlbumCell, HomeState, MobileWindow};
use crate::models::{or_unknown, titles};

/// Nombre d'albums du carrousel « Écoutés récemment » (trois cartes et demie tiennent à
/// l'écran ; chaque carte garde une image de 200 Ko tant que l'Accueil est affiché).
const RECENT_PLAYED: usize = 8;
/// Nombre de morceaux de la liste « Écoutés récemment » (« Tout voir »).
const HISTORY: usize = 100;
/// Cartes « Playlists » : les favoris et trois playlists.
const CARDS: usize = 4;

/// État de l'écran, rangé dans [`App`].
pub(super) struct HomeView {
    collections: Rc<CollectionsModel>,
    played: Rc<AlbumStripModel>,
    added: Rc<AlbumStripModel>,
}

impl HomeView {
    /// Crée les modèles des carrousels, les donne à l'interface et branche ses actions.
    pub(super) fn new(
        ui: &MobileWindow,
        lib: Arc<Library>,
        covers: Rc<RefCell<CoverUi>>,
    ) -> HomeView {
        let collections = Rc::new(CollectionsModel::new(lib.clone(), covers.clone()));
        let played = Rc::new(AlbumStripModel::new(lib.clone(), covers.clone()));
        let added = Rc::new(AlbumStripModel::new(lib, covers));
        let home = ui.global::<HomeState>();
        home.set_collections(ModelRc::from(collections.clone()));
        home.set_played(ModelRc::from(played.clone()));
        home.set_added(ModelRc::from(added.clone()));
        home.on_show_history(|| with_app(|a| a.open_history()));
        home.on_show_added(|| with_app(|a| a.show_recently_added()));
        home.on_show_playlists(|| with_app(|a| a.show_playlists()));
        HomeView {
            collections,
            played,
            added,
        }
    }

    /// Les pochettes ont été régénérées ou le cache vidé : les cartes les redemandent.
    fn covers_changed(&self) {
        self.collections.covers_changed();
        self.played.notify.reset();
        self.added.notify.reset();
    }
}

/// Crochets appelés par `app.rs` pour les trois écrans (Accueil, Bibliothèque, Recherche).
impl App {
    /// Une image vient d'arriver : moyenne pour les cartes, les carrousels et les lignes de
    /// collections, petite pour les lignes de morceaux.
    pub(super) fn screens_image_changed(&self, subject: Subject, size: u32) {
        match (size, subject) {
            (MEDIUM, _) => {
                self.home.collections.image_changed(subject);
                self.library.collections.image_changed(subject);
                self.search.image_changed(subject);
                if let Subject::Album(album) = subject {
                    self.home.played.album_changed(album);
                    self.home.added.album_changed(album);
                }
            }
            (SMALL, Subject::Album(album)) => {
                self.tracks.album_changed(album);
                self.search.recent_album_changed(album);
            }
            (LARGE, Subject::Motif(_)) => self.refresh_intro(),
            _ => {}
        }
    }

    /// De nouvelles miniatures existent sur le disque, ou l'index a changé : tout ce qui est à
    /// l'écran les redemande.
    pub(super) fn screens_covers_changed(&self) {
        self.tracks.covers_changed();
        self.home.covers_changed();
        self.library.collections.covers_changed();
        self.search.covers_changed();
    }

    /// L'appli passe au premier plan ou en arrière-plan. L'interface le sait par
    /// `Activity.foreground` : aucune animation ne tourne en arrière-plan (la lecture y
    /// continue, et avec elle la boucle d'événements).
    pub(super) fn screens_foreground(&mut self, foreground: bool) {
        if let Some(ui) = self.ui() {
            ui.global::<Activity>().set_foreground(foreground);
        }
        if foreground && self.tab == Tab::Home && self.detail.is_none() {
            self.refresh_home();
        }
    }
}

impl App {
    /// Met à jour l'Accueil. Appelé à l'arrivée sur l'écran et au retour au premier plan.
    pub(super) fn refresh_home(&mut self) {
        let Some(ui) = self.ui() else { return };
        ui.global::<HomeState>()
            .set_total(titles(self.lib.track_count()).into());
        self.refresh_home_collections();
        self.home
            .played
            .set(&self.lib, self.recent_played_albums(RECENT_PLAYED));
        self.refresh_intro();
        self.refresh_large_cover();
    }

    /// Cartes « Playlists ».
    pub(super) fn refresh_home_collections(&self) {
        let mut items = self.own_collections();
        items.truncate(CARDS);
        self.home.collections.set(&self.lib, items);
    }

    /// Image de la grande carte quand rien n'est en cours.
    fn refresh_intro(&self) {
        let Some(ui) = self.ui() else { return };
        if self.now.is_some() || self.tab != Tab::Home {
            return;
        }
        let image = self
            .covers
            .borrow_mut()
            .request(&self.lib, Subject::Motif(art::DUSK), LARGE);
        let home = ui.global::<HomeState>();
        home.set_has_intro(image.is_some());
        home.set_intro(image.unwrap_or_default());
    }

    /// Albums arrivés le plus récemment (résultat du thread `onde-browse`).
    pub(super) fn set_recent_added(&self, lib: &Arc<Library>, albums: Vec<AlbumId>) {
        self.home.added.set(lib, albums);
    }

    /// Une écoute vient d'être comptée : elle est notée dans `plays.tsv` (nombre et date de
    /// la dernière écoute de chaque fichier), qui nourrit « Écoutés récemment ». L'écriture
    /// est faite par le thread `persist`.
    pub(super) fn note_play(&mut self, id: TrackId) {
        let Some(path) = self.lib.path(id) else {
            return;
        };
        self.user
            .plays
            .increment(path.to_string_lossy().as_ref(), now_secs());
        onde_appdata::persist::save(
            userdata::plays_file(&self.paths.data_dir),
            self.user.plays.to_text().into_bytes(),
        );
        if self.tab == Tab::Home {
            self.refresh_home();
        }
        if self.detail == Some(Detail::History) {
            self.refresh_list();
        }
    }

    /// Morceaux écoutés, du plus récemment écouté au plus ancien (`max` au plus).
    ///
    /// Coût : un passage sur les fichiers déjà écoutés (pas sur la bibliothèque), puis une
    /// recherche dans l'index des chemins pour les seuls morceaux gardés.
    pub(super) fn history_tracks(&self, max: usize) -> Vec<TrackId> {
        let mut played: Vec<(u64, &str)> = self
            .user
            .plays
            .iter()
            .filter_map(|(path, _)| Some((self.user.plays.last_played(path)?, path)))
            .collect();
        // Plus récents d'abord ; à date égale, l'ordre des chemins (résultat stable).
        played.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        played
            .into_iter()
            .filter_map(|(_, path)| self.path_index.get(&self.lib, path))
            .take(max)
            .collect()
    }

    /// Albums des dernières écoutes, sans doublon, du plus récent au plus ancien.
    fn recent_played_albums(&self, max: usize) -> Vec<AlbumId> {
        let mut albums: Vec<AlbumId> = Vec::with_capacity(max);
        // Plusieurs morceaux d'un même album se suivent souvent : on regarde un peu plus
        // loin que `max` morceaux pour remplir le carrousel.
        for id in self.history_tracks(max * 8) {
            if let Some(t) = self.lib.track(id)
                && !albums.contains(&t.album)
            {
                albums.push(t.album);
                if albums.len() == max {
                    break;
                }
            }
        }
        albums
    }

    /// « Tout voir » d'« Écoutés récemment » : la liste des derniers morceaux écoutés.
    pub fn open_history(&mut self) {
        self.detail = Some(Detail::History);
        self.refresh_list();
    }

    /// Morceaux de la vue détail « Écoutés récemment ».
    pub(super) fn history_list(&self) -> Vec<TrackId> {
        self.history_tracks(HISTORY)
    }
}

/// Albums d'un carrousel. Les pochettes ne sont demandées que pour les cartes créées par
/// l'interface (donc seulement quand l'Accueil est affiché).
pub(super) struct AlbumStripModel {
    lib: RefCell<Arc<Library>>,
    albums: RefCell<Vec<AlbumId>>,
    covers: Rc<RefCell<CoverUi>>,
    notify: ModelNotify,
}

impl AlbumStripModel {
    fn new(lib: Arc<Library>, covers: Rc<RefCell<CoverUi>>) -> Self {
        AlbumStripModel {
            lib: RefCell::new(lib),
            albums: RefCell::new(Vec::new()),
            covers,
            notify: ModelNotify::default(),
        }
    }

    /// Remplace les albums ; ne prévient l'interface que si quelque chose a changé (les
    /// cartes ne sont pas recréées à chaque retour sur l'Accueil).
    fn set(&self, lib: &Arc<Library>, albums: Vec<AlbumId>) {
        let same_lib = Arc::ptr_eq(&self.lib.borrow(), lib);
        if same_lib && *self.albums.borrow() == albums {
            return;
        }
        *self.lib.borrow_mut() = lib.clone();
        *self.albums.borrow_mut() = albums;
        self.notify.reset();
    }

    fn album_changed(&self, album: AlbumId) {
        let row = self.albums.borrow().iter().position(|&a| a == album);
        if let Some(row) = row {
            self.notify.row_changed(row);
        }
    }
}

impl Model for AlbumStripModel {
    type Data = AlbumCell;
    fn row_count(&self) -> usize {
        self.albums.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<AlbumCell> {
        let album = *self.albums.borrow().get(row)?;
        let lib = self.lib.borrow();
        let rec = lib.album(album)?;
        let img = self.covers.borrow_mut().get(&lib, album, MEDIUM);
        // Sans nom d'album, c'est l'artiste que l'on affiche (comme dans la Bibliothèque).
        let artist = or_unknown(lib.str(rec.artist), "Artiste inconnu");
        Some(AlbumCell {
            id: album as i32,
            title: match lib.str(rec.title) {
                "" => artist.clone(),
                title => title.into(),
            },
            artist,
            has_cover: img.is_some(),
            cover: img.unwrap_or_default(),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
