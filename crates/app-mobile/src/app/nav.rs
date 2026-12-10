//! Navigation : onglet courant, vue détail (album, playlist, favoris), liste de morceaux
//! affichée, recherche. Sous-module de `app` : il agit sur l'état de l'appli ([`App`]) sans
//! élargir ce que `app.rs` expose.
//!
//! Un seul modèle de morceaux (`App::tracks`) sert à tous les écrans qui montrent une liste
//! (Bibliothèque, détail, Recherche) : [`App::refresh_list`] le remplit selon l'endroit où l'on
//! est. « Tout lire » et le toucher d'une ligne lisent ce modèle.

use onde_library::{AlbumId, TrackId, TrackSort};
use slint::{ComponentHandle, SharedString};

use super::{App, with_app};
use crate::generated::{HomeState, LibraryState, MobileWindow};
use crate::models::or_unknown;
use crate::workers::SearchMsg;

/// Onglets de la barre du bas (mêmes numéros que `Tabs` dans `ui/state.slint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Library,
    Playlists,
    Search,
    Settings,
}

impl Tab {
    fn from_index(i: i32) -> Tab {
        match i {
            1 => Tab::Library,
            2 => Tab::Playlists,
            3 => Tab::Search,
            4 => Tab::Settings,
            _ => Tab::Home,
        }
    }

    fn index(self) -> i32 {
        match self {
            Tab::Home => 0,
            Tab::Library => 1,
            Tab::Playlists => 2,
            Tab::Search => 3,
            Tab::Settings => 4,
        }
    }
}

/// Ce que montre l'onglet Bibliothèque (contrôle segmenté).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LibraryView {
    Tracks,
    Albums,
}

/// Vue détail ouverte par-dessus un onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Detail {
    Album(AlbumId),
    Playlist(u64),
    Favorites,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// Branche les actions de navigation qui n'existent que dans les globaux de l'interface
/// (les autres passent par les rappels historiques de `MobileWindow`, voir `main.rs`).
pub(super) fn wire(ui: &MobileWindow) {
    let library = ui.global::<LibraryState>();
    library.on_set_library_view(|view| with_app(|a| a.set_library_view(view)));
    library.on_open_favorites(|| with_app(|a| a.open_favorites()));
}

impl App {
    pub fn select_tab(&mut self, tab: i32) {
        self.tab = Tab::from_index(tab);
        self.detail = None;
        self.refresh_list();
    }

    pub fn back(&mut self) {
        self.detail = None;
        self.refresh_list();
    }

    pub fn open_album(&mut self, id: i32) {
        self.detail = Some(Detail::Album(id.max(0) as u32));
        self.refresh_list();
    }

    pub fn open_playlist(&mut self, id: i32) {
        self.detail = Some(Detail::Playlist(id.max(0) as u64));
        self.refresh_list();
    }

    /// Les favoris : une vue détail comme une playlist (ouverte depuis Playlists ou l'Accueil).
    pub fn open_favorites(&mut self) {
        self.detail = Some(Detail::Favorites);
        self.refresh_list();
    }

    /// Onglet Bibliothèque : 0 = morceaux, 1 = albums.
    pub fn set_library_view(&mut self, view: i32) {
        self.library_view = if view == 1 {
            LibraryView::Albums
        } else {
            LibraryView::Tracks
        };
        self.refresh_list();
    }

    pub fn layout_changed(&self) {
        if let Some(ui) = self.ui() {
            let w = ui.get_content_width();
            // Au moins 2 albums par ligne ; 3 sur un écran large (iPad, paysage).
            let per_row = if w > 600.0 { 3 } else { 2 };
            if self.albums.per_row.replace(per_row) != per_row {
                self.albums.reset();
            }
        }
    }

    /// Tous les morceaux, dans l'ordre de la bibliothèque (par artiste).
    fn all_tracks(&self) -> Vec<TrackId> {
        self.lib.sorted(TrackSort::Artist).to_vec()
    }

    /// Les favoris présents dans la bibliothèque, du plus récent au plus ancien.
    fn favorite_tracks(&self) -> Vec<TrackId> {
        self.user
            .favorites
            .items()
            .iter()
            .rev()
            .filter_map(|p| self.path_index.get(&self.lib, p))
            .collect()
    }

    /// Recalcule la liste affichée (onglet, détail, recherche).
    pub(super) fn refresh_list(&mut self) {
        let Some(ui) = self.ui() else { return };
        let lib = self.lib.clone();
        let (title, subtitle, ids): (SharedString, String, Option<Vec<TrackId>>) =
            match (self.detail, self.tab) {
                (Some(Detail::Album(a)), _) => {
                    let rec = lib.album(a);
                    let ids = lib.album_tracks(a).to_vec();
                    let sub = format!(
                        "{} · {}",
                        or_unknown(rec.map_or("", |r| lib.str(r.artist)), "Artiste inconnu"),
                        plural(ids.len(), "morceau", "morceaux")
                    );
                    (
                        or_unknown(rec.map_or("", |r| lib.str(r.title)), "Titres divers"),
                        sub,
                        Some(ids),
                    )
                }
                (Some(Detail::Playlist(id)), _) => match self.user.playlists.get(id) {
                    Some(p) => {
                        let ids: Vec<TrackId> = p
                            .items
                            .iter()
                            .filter_map(|path| self.path_index.get(&lib, path))
                            .collect();
                        let sub = plural(ids.len(), "morceau", "morceaux");
                        (p.name.as_str().into(), sub, Some(ids))
                    }
                    None => ("Playlist".into(), String::new(), Some(Vec::new())),
                },
                (Some(Detail::Favorites), _) => {
                    let ids = self.favorite_tracks();
                    let sub = plural(ids.len(), "morceau", "morceaux");
                    ("Favoris".into(), sub, Some(ids))
                }
                // Accueil : « Tout lire » lit toute la bibliothèque.
                (None, Tab::Home) => ("Accueil".into(), String::new(), Some(self.all_tracks())),
                (None, Tab::Library) => match self.library_view {
                    LibraryView::Tracks => (
                        "Bibliothèque".into(),
                        plural(lib.track_count(), "morceau", "morceaux"),
                        Some(self.all_tracks()),
                    ),
                    LibraryView::Albums => {
                        self.albums.set(&lib, lib.albums_by_title().to_vec());
                        (
                            "Bibliothèque".into(),
                            plural(lib.album_count(), "album", "albums"),
                            None,
                        )
                    }
                },
                (None, Tab::Playlists) => (
                    "Playlists".into(),
                    plural(self.user.playlists.all().len(), "playlist", "playlists"),
                    None,
                ),
                (None, Tab::Search) => {
                    // Les résultats arrivent du thread de recherche (`search_done`) ; en
                    // attendant, ou sans texte, la liste est vide.
                    self.send_query();
                    ("Recherche".into(), String::new(), Some(Vec::new()))
                }
                (None, Tab::Settings) => ("Réglages".into(), String::new(), None),
            };
        if let Some(ids) = ids {
            self.tracks.set(&lib, ids);
            self.tracks.set_playing(self.now);
        }
        ui.set_tab(self.tab.index());
        ui.set_detail(self.detail.is_some());
        ui.set_list_title(title);
        ui.set_list_subtitle(subtitle.into());
        ui.set_tracks_scroll(0.0);
        ui.global::<LibraryState>()
            .set_library_view(match self.library_view {
                LibraryView::Tracks => 0,
                LibraryView::Albums => 1,
            });
        self.refresh_counts();
    }

    /// Nombres affichés par l'Accueil et l'onglet Playlists.
    pub(super) fn refresh_counts(&self) {
        let Some(ui) = self.ui() else { return };
        ui.global::<LibraryState>()
            .set_favorites_count(self.favorite_tracks().len() as i32);
        ui.global::<HomeState>()
            .set_track_count(self.lib.track_count() as i32);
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
            // Champ vidé : la liste se vide (et une réponse en route sera ignorée).
            self.refresh_list();
            return;
        }
        self.send_query();
    }

    pub fn search_done(&mut self, generation: u64, ids: Vec<TrackId>) {
        if generation != self.search_generation || self.tab != Tab::Search || self.detail.is_some()
        {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.set_list_subtitle(slint::format!(
                "{}",
                plural(ids.len(), "résultat", "résultats")
            ));
        }
        self.tracks.set(&self.lib, ids);
        self.tracks.set_playing(self.now);
    }
}
