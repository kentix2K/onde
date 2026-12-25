//! Onglet Recherche : le texte tapé part au thread de recherche (`workers.rs` : recherche
//! floue d'`onde-library`, tolérante aux fautes de frappe), qui renvoie les morceaux, les
//! albums et les artistes trouvés. Sous-module de `app` : il agit sur l'état de l'appli
//! ([`App`]).
//!
//! Les derniers résultats sont gardés pour les remettre tout de suite en revenant d'une vue
//! détail (album ou artiste ouvert depuis les résultats).
//!
//! « Récents » : les morceaux lancés depuis les résultats, du plus récent au plus ancien
//! (`recent-searches.txt`, un chemin par ligne).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{AlbumId, Library, TrackId};
use slint::{ComponentHandle, ModelRc};

use super::nav::Tab;
use super::{App, with_app};
use crate::collections::{CollectionsModel, Entry};
use crate::covers_ui::{CoverUi, Subject};
use crate::generated::{MobileWindow, SearchState};
use crate::models::TracksModel;
use crate::workers::{Found, SearchMsg};

/// Fichier des morceaux trouvés récemment, dans le dossier de données.
pub const RECENT_SEARCHES: &str = "recent-searches.txt";
/// Nombre de morceaux gardés.
const RECENTS: usize = 12;

/// État de l'onglet, rangé dans [`App`].
pub(super) struct SearchView {
    albums: Rc<CollectionsModel>,
    artists: Rc<CollectionsModel>,
    /// « Récents » : chemins gardés, et le modèle de ceux qui sont dans la bibliothèque.
    recent_paths: Vec<String>,
    recents: Rc<TracksModel>,
    /// Derniers résultats reçus : texte cherché, index, résultats.
    last: Option<(String, Arc<Library>, Found)>,
}

impl SearchView {
    /// Crée les modèles des résultats, les donne à l'interface et branche ses actions.
    pub(super) fn new(
        ui: &MobileWindow,
        lib: Arc<Library>,
        covers: Rc<RefCell<CoverUi>>,
        fav: Rc<RefCell<Vec<bool>>>,
        data_dir: &Path,
    ) -> SearchView {
        let albums = Rc::new(CollectionsModel::new(lib.clone(), covers.clone()));
        let artists = Rc::new(CollectionsModel::new(lib.clone(), covers.clone()));
        let recents = Rc::new(TracksModel::new(lib, fav, covers));
        let state = ui.global::<SearchState>();
        state.set_albums(ModelRc::from(albums.clone()));
        state.set_artists(ModelRc::from(artists.clone()));
        state.set_recents(ModelRc::from(recents.clone()));
        state.on_play_result(|row| with_app(|a| a.play_result(row.max(0) as usize)));
        state.on_play_recent(|row| with_app(|a| a.play_recent(row.max(0) as usize)));
        state.on_remove_recent(|row| with_app(|a| a.remove_recent(row.max(0) as usize)));
        let recent_paths = std::fs::read_to_string(data_dir.join(RECENT_SEARCHES))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .take(RECENTS)
            .map(str::to_string)
            .collect();
        SearchView {
            albums,
            artists,
            recent_paths,
            recents,
            last: None,
        }
    }

    /// Une image de collection vient d'arriver.
    pub(super) fn image_changed(&self, subject: Subject) {
        self.albums.image_changed(subject);
        self.artists.image_changed(subject);
    }

    /// Une pochette de morceau vient d'arriver.
    pub(super) fn recent_album_changed(&self, album: AlbumId) {
        self.recents.album_changed(album);
    }

    pub(super) fn set_playing(&self, now: Option<TrackId>) {
        self.recents.set_playing(now);
    }

    /// Les pochettes ont été régénérées ou le cache vidé.
    pub(super) fn covers_changed(&self) {
        self.albums.covers_changed();
        self.artists.covers_changed();
        self.recents.covers_changed();
    }
}

impl App {
    // ------------------------------------------------------------------ récents

    /// Remplit « Récents » : les morceaux gardés qui sont dans la bibliothèque.
    fn refresh_recents(&self) {
        let ids = self
            .search
            .recent_paths
            .iter()
            .filter_map(|p| self.path_index.get(&self.lib, p))
            .collect();
        self.search.recents.set(&self.lib, ids);
        self.search.recents.set_playing(self.now);
    }

    fn save_recents(&self) {
        onde_appdata::persist::save(
            self.paths.data_dir.join(RECENT_SEARCHES),
            self.search.recent_paths.join("\n").into_bytes(),
        );
        self.refresh_recents();
    }

    /// Un morceau est lancé depuis les résultats : il passe en tête des « Récents ».
    fn play_result(&mut self, row: usize) {
        if let Some(path) = self.tracks.id_at(row).and_then(|id| self.lib.path(id)) {
            let path = path.to_string_lossy().into_owned();
            self.search.recent_paths.retain(|p| *p != path);
            self.search.recent_paths.insert(0, path);
            self.search.recent_paths.truncate(RECENTS);
            self.save_recents();
        }
        self.play_row(row);
    }

    fn play_recent(&mut self, row: usize) {
        let ids = self.search.recents.ids.borrow().clone();
        self.play_from(ids, row);
    }

    fn remove_recent(&mut self, row: usize) {
        let Some(id) = self.search.recents.id_at(row) else {
            return;
        };
        let (lib, index) = (&self.lib, &self.path_index);
        self.search
            .recent_paths
            .retain(|p| index.get(lib, p) != Some(id));
        self.save_recents();
    }

    // ------------------------------------------------------------------ recherche

    /// Nouvel index : les résultats gardés ne valent plus.
    pub(super) fn search_library_changed(&mut self) {
        self.search.last = None;
    }

    /// Affiche l'onglet Recherche : les derniers résultats s'ils correspondent encore au
    /// texte, sinon rien le temps que le thread de recherche réponde.
    pub(super) fn refresh_search(&mut self) {
        let fresh = self
            .search
            .last
            .as_ref()
            .is_some_and(|(text, lib, _)| *text == self.query && Arc::ptr_eq(lib, &self.lib));
        if fresh && !self.query.trim().is_empty() {
            self.show_search_results();
            return;
        }
        self.search.last = None;
        self.refresh_recents();
        self.show_search_results();
        self.send_query();
    }

    /// Envoie le texte cherché au thread de recherche (rien si le champ est vide).
    fn send_query(&mut self) {
        self.search_generation += 1;
        if self.query.trim().is_empty() {
            return;
        }
        let _ = self.search_tx.send(SearchMsg::Query {
            generation: self.search_generation,
            text: self.query.clone(),
        });
    }

    pub fn search_changed(&mut self, text: String) {
        self.query = text;
        if self.query.trim().is_empty() {
            // Champ vidé : les listes se vident (et une réponse en route sera ignorée).
            self.search.last = None;
            self.search_generation += 1;
            if self.tab == Tab::Search && self.detail.is_none() {
                self.show_search_results();
            }
            return;
        }
        self.send_query();
    }

    pub fn search_done(&mut self, generation: u64, lib: Arc<Library>, found: Found) {
        if generation != self.search_generation || !Arc::ptr_eq(&lib, &self.lib) {
            return;
        }
        self.search.last = Some((self.query.clone(), lib, found));
        if self.tab == Tab::Search && self.detail.is_none() {
            self.show_search_results();
        }
    }

    /// Pose les derniers résultats (ou des listes vides) dans les modèles de l'interface.
    fn show_search_results(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<SearchState>();
        let lib = self.lib.clone();
        let (tracks, albums, artists) = match self.search.last.as_ref() {
            Some((_, _, found)) => (
                found.tracks.clone(),
                found.albums.clone(),
                found.artists.clone(),
            ),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        state.set_searched(self.search.last.is_some());
        state.set_track_count(tracks.len() as i32);
        self.tracks.set(&lib, tracks);
        self.tracks.set_playing(self.now);
        self.search
            .albums
            .set(&lib, albums.into_iter().map(Entry::Album).collect());
        self.search
            .artists
            .set(&lib, artists.into_iter().map(Entry::Artist).collect());
        if self.scroll_restore {
            // Retour d'une vue détail : la liste des morceaux, que la vue détail a fait
            // défiler, retrouve sa position (les autres listes ont gardé la leur).
            ui.set_tracks_scroll(self.scroll_saved);
        } else {
            ui.set_tracks_scroll(0.0);
            state.set_list_scroll(0.0);
        }
    }
}
