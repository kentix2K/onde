//! Navigation : onglet courant, vue détail (album, artiste, dossier, playlist, favoris,
//! écoutes récentes), liste de morceaux affichée. Sous-module de `app` : il agit sur l'état de
//! l'appli ([`App`]) sans élargir ce que `app.rs` expose.
//!
//! Un seul modèle de morceaux (`App::tracks`) sert à tous les écrans qui montrent une liste
//! (Bibliothèque, détail, Recherche) : [`App::refresh_list`] le remplit selon l'endroit où l'on
//! est. « Lire » et le toucher d'une ligne lisent ce modèle. Les écrans eux-mêmes sont dans
//! `home.rs`, `library_view.rs` et `search_view.rs`.

use onde_library::{AlbumId, TrackId};
use slint::{ComponentHandle, SharedString};

use super::library_view::titles;
use super::{App, with_app};
use crate::generated::{LibraryState, MobileWindow};
use crate::models::or_unknown;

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

    pub(super) fn index(self) -> i32 {
        match self {
            Tab::Home => 0,
            Tab::Library => 1,
            Tab::Playlists => 2,
            Tab::Search => 3,
            Tab::Settings => 4,
        }
    }
}

/// Vue détail ouverte par-dessus un onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Detail {
    Album(AlbumId),
    /// Numéro de l'artiste (position dans `Library::artists`).
    Artist(u32),
    /// Numéro du dossier (`FolderId`).
    Folder(u32),
    Playlist(u64),
    Favorites,
    /// Derniers morceaux écoutés (« Tout voir » d'« Écoutés récemment »).
    History,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// Branche les actions de navigation qui n'existent que dans les globaux de l'interface
/// (les autres passent par les rappels historiques de `MobileWindow`, voir `main.rs`).
pub(super) fn wire(ui: &MobileWindow) {
    let library = ui.global::<LibraryState>();
    library.on_open_favorites(|| with_app(|a| a.open_favorites()));
}

impl App {
    pub fn select_tab(&mut self, tab: i32) {
        let tab = Tab::from_index(tab);
        if self.tab == Tab::Home && tab != Tab::Home {
            self.leave_home();
        }
        self.tab = tab;
        self.detail = None;
        self.refresh_list();
    }

    /// Referme la vue détail : l'écran d'où l'on vient retrouve sa position de défilement.
    pub fn back(&mut self) {
        self.detail = None;
        self.scroll_restore = true;
        self.refresh_list();
        self.scroll_restore = false;
    }

    /// Ouvre une vue détail, en notant où en était la liste de l'écran que l'on quitte.
    pub(super) fn open_detail(&mut self, detail: Detail) {
        if self.detail.is_none()
            && let Some(ui) = self.ui()
        {
            self.scroll_saved = ui.get_tracks_scroll();
        }
        self.detail = Some(detail);
        self.refresh_list();
    }

    pub fn open_album(&mut self, id: i32) {
        self.open_detail(Detail::Album(id.max(0) as u32));
    }

    pub fn open_playlist(&mut self, id: i32) {
        self.open_detail(Detail::Playlist(id.max(0) as u64));
    }

    /// Les favoris : une vue détail comme une playlist (ouverte depuis Playlists ou l'Accueil).
    pub fn open_favorites(&mut self) {
        self.open_detail(Detail::Favorites);
    }

    pub fn layout_changed(&self) {
        if let Some(ui) = self.ui() {
            let w = ui.get_content_width();
            // Au moins 2 albums par ligne ; 3 sur un écran large (iPad, paysage).
            let per_row = if w > 600.0 { 3 } else { 2 };
            if self.albums.per_row.replace(per_row) != per_row {
                self.albums.reset();
            }
            self.search_layout_changed(per_row);
        }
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

    /// Recalcule ce que montre l'écran courant (onglet ou vue détail).
    pub(super) fn refresh_list(&mut self) {
        let Some(ui) = self.ui() else { return };
        let lib = self.lib.clone();
        // Vue détail : titre, sous-titre et morceaux, posés tout de suite.
        let detail: Option<(SharedString, String, Vec<TrackId>)> = match self.detail {
            Some(Detail::Album(a)) => {
                let rec = lib.album(a);
                let ids = lib.album_tracks(a).to_vec();
                let sub = format!(
                    "{} · {}",
                    or_unknown(rec.map_or("", |r| lib.str(r.artist)), "Artiste inconnu"),
                    titles(ids.len())
                );
                Some((
                    or_unknown(rec.map_or("", |r| lib.str(r.title)), "Titres divers"),
                    sub,
                    ids,
                ))
            }
            Some(Detail::Artist(a)) => {
                let rec = lib.artists().get(a as usize);
                let ids = self.artist_tracks(a);
                let mut sub = titles(ids.len());
                if let Some(n) = rec.map(|r| r.album_count).filter(|&n| n > 1) {
                    sub.push_str(&format!(" · {n} albums"));
                }
                Some((
                    or_unknown(rec.map_or("", |r| lib.str(r.name)), "Artiste inconnu"),
                    sub,
                    ids,
                ))
            }
            Some(Detail::Folder(f)) => {
                let ids = self.folder_tracks(f);
                let name = self.folder_name(f);
                // « Artiste / Album » : le dernier dossier en titre, ce qui précède ensuite.
                let (title, sub) = match name.rsplit_once(" / ") {
                    Some((parent, last)) => (
                        last.to_string(),
                        format!("{parent} · {}", titles(ids.len())),
                    ),
                    None => (name.clone(), titles(ids.len())),
                };
                Some((title.into(), sub, ids))
            }
            Some(Detail::Playlist(id)) => Some(match self.user.playlists.get(id) {
                Some(p) => {
                    let ids: Vec<TrackId> = p
                        .items
                        .iter()
                        .filter_map(|path| self.path_index.get(&lib, path))
                        .collect();
                    (p.name.as_str().into(), titles(ids.len()), ids)
                }
                None => ("Playlist".into(), String::new(), Vec::new()),
            }),
            Some(Detail::Favorites) => {
                let ids = self.favorite_tracks();
                Some(("Favoris".into(), titles(ids.len()), ids))
            }
            Some(Detail::History) => {
                let ids = self.history_list();
                Some(("Écoutés récemment".into(), titles(ids.len()), ids))
            }
            None => None,
        };
        ui.set_tab(self.tab.index());
        if let Some((title, subtitle, ids)) = detail {
            self.tracks.set(&lib, ids);
            self.tracks.set_playing(self.now);
            ui.set_list_title(title);
            ui.set_list_subtitle(subtitle.into());
            ui.set_tracks_scroll(0.0);
        } else {
            // Onglet : chaque écran s'occupe de ses listes.
            match self.tab {
                Tab::Home => self.refresh_home(),
                Tab::Library => self.refresh_library(),
                Tab::Playlists => ui.set_list_subtitle(
                    plural(self.user.playlists.all().len(), "playlist", "playlists").into(),
                ),
                Tab::Search => self.refresh_search(),
                Tab::Settings => {}
            }
        }
        ui.set_detail(self.detail.is_some());
        self.refresh_counts();
    }

    /// Nombre de favoris, affiché par l'Accueil et l'onglet Playlists.
    pub(super) fn refresh_counts(&self) {
        let Some(ui) = self.ui() else { return };
        ui.global::<LibraryState>()
            .set_favorites_count(self.favorite_tracks().len() as i32);
    }
}
