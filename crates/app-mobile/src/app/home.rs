//! Écran d'accueil : salutation selon l'heure locale, carrousel « Écoutés récemment » (albums
//! des dernières écoutes, d'après `plays.tsv`), carrousel « Ajoutés récemment » (albums
//! arrivés le plus récemment sur l'appareil, calculés par le thread `onde-browse`).
//! Sous-module de `app` : il agit sur l'état de l'appli ([`App`]).
//!
//! Aucun timer : la salutation et les carrousels sont remis à jour quand on arrive sur
//! l'Accueil, quand l'appli revient au premier plan, et quand une écoute est comptée.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use onde_appdata::userdata;
use onde_library::{AlbumId, Library, TrackId};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker};

use super::nav::{Detail, Tab};
use super::{App, now_secs, with_app};
use crate::covers_ui::{CoverUi, MEDIUM, SMALL};
use crate::generated::{Activity, AlbumCell, HomeState, MobileWindow};
use crate::models::or_unknown;

/// Nombre d'albums du carrousel « Écoutés récemment » (trois cartes et demie tiennent à
/// l'écran ; chaque carte garde une image de 77 Ko tant que l'Accueil est affiché).
const RECENT_PLAYED: usize = 8;
/// Nombre de morceaux de la liste « Écoutés récemment » (« Tout voir »).
const HISTORY: usize = 100;
/// Taille des pochettes des carrousels.
const STRIP_COVER: u32 = MEDIUM;

/// État de l'écran, rangé dans [`App`].
pub(super) struct HomeView {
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
        let played = Rc::new(AlbumStripModel::new(lib.clone(), covers.clone()));
        let added = Rc::new(AlbumStripModel::new(lib, covers));
        let home = ui.global::<HomeState>();
        home.set_played(ModelRc::from(played.clone()));
        home.set_added(ModelRc::from(added.clone()));
        home.on_show_history(|| with_app(|a| a.open_history()));
        home.on_show_added(|| with_app(|a| a.show_recently_added()));
        HomeView { played, added }
    }

    /// La pochette d'un album vient d'arriver.
    pub(super) fn album_changed(&self, album: AlbumId) {
        self.played.album_changed(album);
        self.added.album_changed(album);
    }

    /// Les pochettes ont été régénérées ou le cache vidé : les cartes les redemandent.
    pub(super) fn covers_changed(&self) {
        self.played.notify.reset();
        self.added.notify.reset();
    }
}

/// Crochets appelés par `app.rs` pour les trois écrans de ce dossier (Accueil, Bibliothèque,
/// Recherche).
impl App {
    /// La pochette d'un album vient d'arriver : moyenne pour les carrousels de l'Accueil,
    /// petite pour les lignes d'artistes et de dossiers, grande (256 px) pour les grilles.
    pub(super) fn screens_album_changed(&self, album: AlbumId, size: u32) {
        if size == STRIP_COVER {
            self.home.album_changed(album);
        } else if size == SMALL {
            self.library.album_changed(album);
        }
        self.search.album_changed(album, size);
    }

    /// On quitte l'Accueil pour un autre onglet : les pochettes de ses carrousels sont
    /// rendues (elles seront redécodées au retour, hors du thread UI).
    pub(super) fn leave_home(&self) {
        self.covers.borrow_mut().forget_size(STRIP_COVER);
    }

    /// De nouvelles miniatures existent sur le disque : tout ce qui est à l'écran les
    /// redemande.
    pub(super) fn screens_covers_changed(&self) {
        self.home.covers_changed();
        self.library.covers_changed();
        self.search.covers_changed();
    }

    /// L'appli passe au premier plan ou en arrière-plan. L'interface le sait par
    /// `Activity.foreground` : aucune animation ne tourne en arrière-plan (la lecture y
    /// continue, et avec elle la boucle d'événements).
    pub(super) fn screens_foreground(&self, foreground: bool) {
        if let Some(ui) = self.ui() {
            ui.global::<Activity>().set_foreground(foreground);
        }
        if foreground && self.tab == Tab::Home && self.detail.is_none() {
            self.refresh_home();
        }
    }
}

impl App {
    /// Met à jour la salutation et « Écoutés récemment ». Appelé à l'arrivée sur l'Accueil et
    /// au retour au premier plan : pas de timer pour passer de « Bonjour » à « Bonsoir ».
    pub(super) fn refresh_home(&self) {
        let Some(ui) = self.ui() else { return };
        ui.global::<HomeState>()
            .set_greeting(crate::clock::greeting(crate::clock::local_hour()).into());
        self.home
            .played
            .set(&self.lib, self.recent_played_albums(RECENT_PLAYED));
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
        let img = self.covers.borrow_mut().get(&lib, album, STRIP_COVER);
        Some(AlbumCell {
            id: album as i32,
            title: or_unknown(lib.str(rec.title), "Titres divers"),
            artist: or_unknown(lib.str(rec.artist), "Artiste inconnu"),
            has_cover: img.is_some(),
            cover: img.unwrap_or_default(),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
