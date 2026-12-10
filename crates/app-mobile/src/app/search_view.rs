//! Onglet Recherche : le texte tapé part au thread de recherche (`workers.rs` : recherche
//! floue d'`onde-library`, tolérante aux fautes de frappe), qui renvoie les morceaux, les
//! albums et les artistes trouvés. Sous-module de `app` : il agit sur l'état de l'appli
//! ([`App`]).
//!
//! Les derniers résultats sont gardés pour les remettre tout de suite en revenant d'une vue
//! détail (album ou artiste ouvert depuis les résultats).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use onde_library::Library;
use slint::{ComponentHandle, ModelRc};

use super::library_view::{GroupsModel, thousands, titles};
use super::nav::{Detail, Tab};
use super::{App, with_app};
use crate::browse::{Places, View};
use crate::covers_ui::CoverUi;
use crate::generated::{MobileWindow, SearchState};
use crate::models::AlbumGridModel;
use crate::workers::{Found, SearchMsg};

/// État de l'onglet, rangé dans [`App`].
pub(super) struct SearchView {
    albums: Rc<AlbumGridModel>,
    artists: Rc<GroupsModel>,
    /// Derniers résultats reçus : texte cherché, index, résultats.
    last: Option<(String, Arc<Library>, Found)>,
}

impl SearchView {
    /// Crée les modèles des résultats, les donne à l'interface et branche ses actions.
    pub(super) fn new(
        ui: &MobileWindow,
        lib: Arc<Library>,
        covers: Rc<RefCell<CoverUi>>,
        places: Places,
    ) -> SearchView {
        let albums = Rc::new(AlbumGridModel::new(lib.clone(), covers.clone()));
        let artists = Rc::new(GroupsModel::new(lib, covers, places));
        let state = ui.global::<SearchState>();
        state.set_album_rows(ModelRc::from(albums.clone()));
        state.set_artists(ModelRc::from(artists.clone()));
        state.on_open_artist(|id| with_app(|a| a.open_detail(Detail::Artist(id.max(0) as u32))));
        SearchView {
            albums,
            artists,
            last: None,
        }
    }

    /// La pochette d'un album vient d'arriver (`size` : 256 pour la grille d'albums, petite
    /// pour les lignes d'artistes).
    pub(super) fn album_changed(&self, album: onde_library::AlbumId, size: u32) {
        if size == 256 {
            self.albums.album_changed(album);
        } else if size == crate::covers_ui::SMALL {
            self.artists.album_changed(album);
        }
    }

    /// Les pochettes ont été régénérées ou le cache vidé.
    pub(super) fn covers_changed(&self) {
        self.albums.reset();
        self.artists.reset();
    }
}

impl App {
    /// Nouvel index : les résultats gardés ne valent plus.
    pub(super) fn search_library_changed(&mut self) {
        self.search.last = None;
    }

    pub(super) fn search_layout_changed(&self, per_row: usize) {
        if self.search.albums.per_row.replace(per_row) != per_row {
            self.search.albums.reset();
        }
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
        let has_results = self.search.last.is_some();
        state.set_searched(has_results);
        state.set_track_count(tracks.len() as i32);
        state.set_album_count(albums.len() as i32);
        state.set_artist_count(artists.len() as i32);
        let summary = if has_results {
            format!(
                "{} · {} album{} · {} artiste{}",
                titles(tracks.len()),
                thousands(albums.len()),
                if albums.len() > 1 { "s" } else { "" },
                thousands(artists.len()),
                if artists.len() > 1 { "s" } else { "" },
            )
        } else {
            String::new()
        };
        state.set_summary(summary.into());
        self.tracks.set(&lib, tracks);
        self.tracks.set_playing(self.now);
        self.search.albums.set(&lib, albums);
        self.search.artists.set(&lib, View::Artists, artists);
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
