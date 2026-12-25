//! Navigation : onglet courant, vue détail (album, artiste, dossier, playlist, favoris,
//! écoutes récentes), liste de morceaux affichée. Sous-module de `app` : il agit sur l'état de
//! l'appli ([`App`]) sans élargir ce que `app.rs` expose.
//!
//! Un seul modèle de morceaux (`App::tracks`) sert à tous les écrans qui montrent une liste
//! (Bibliothèque, détail, Recherche) : [`App::refresh_list`] le remplit selon l'endroit où l'on
//! est. « Lire » et le toucher d'une ligne lisent ce modèle. Les écrans eux-mêmes sont dans
//! `home.rs`, `library_view.rs` et `search_view.rs`.

use onde_library::{AlbumId, TrackId};
use slint::SharedString;

use super::App;
use crate::models::{or_unknown, titles};

/// Onglets de la barre du bas (mêmes numéros que `Tabs` dans `ui/state.slint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Search,
    Library,
}

impl Tab {
    fn from_index(i: i32) -> Tab {
        match i {
            1 => Tab::Search,
            2 => Tab::Library,
            _ => Tab::Home,
        }
    }

    pub(super) fn index(self) -> i32 {
        match self {
            Tab::Home => 0,
            Tab::Search => 1,
            Tab::Library => 2,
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

impl App {
    pub fn select_tab(&mut self, tab: i32) {
        self.tab = Tab::from_index(tab);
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

    /// Les favoris présents dans la bibliothèque, du plus récent au plus ancien.
    pub(super) fn favorite_tracks(&self) -> Vec<TrackId> {
        self.user
            .favorites
            .items()
            .iter()
            .rev()
            .filter_map(|p| self.path_index.get(&self.lib, p))
            .collect()
    }

    /// Titre, sous-titre et morceaux d'une vue détail.
    pub(super) fn detail_content(&self, detail: Detail) -> (SharedString, String, Vec<TrackId>) {
        let lib = &self.lib;
        match detail {
            Detail::Album(a) => {
                let rec = lib.album(a);
                let ids = lib.album_tracks(a).to_vec();
                let artist = or_unknown(rec.map_or("", |r| lib.str(r.artist)), "Artiste inconnu");
                match rec.map(|r| lib.str(r.title)).filter(|t| !t.is_empty()) {
                    Some(title) => (
                        title.into(),
                        format!("{artist} · {}", titles(ids.len())),
                        ids,
                    ),
                    // Morceaux sans nom d'album : sous le nom de l'artiste.
                    None => (artist, titles(ids.len()), ids),
                }
            }
            Detail::Artist(a) => {
                let rec = lib.artists().get(a as usize);
                let ids = self.artist_tracks(a);
                let mut sub = titles(ids.len());
                if let Some(n) = rec.map(|r| r.album_count).filter(|&n| n > 1) {
                    sub.push_str(&format!(" · {n} albums"));
                }
                (
                    or_unknown(rec.map_or("", |r| lib.str(r.name)), "Artiste inconnu"),
                    sub,
                    ids,
                )
            }
            Detail::Folder(f) => {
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
                (title.into(), sub, ids)
            }
            Detail::Playlist(id) => match self.user.playlists.get(id) {
                Some(p) => {
                    let ids: Vec<TrackId> = p
                        .items
                        .iter()
                        .filter_map(|path| self.path_index.get(lib, path))
                        .collect();
                    (p.name.as_str().into(), titles(ids.len()), ids)
                }
                None => ("Playlist".into(), String::new(), Vec::new()),
            },
            Detail::Favorites => {
                let ids = self.favorite_tracks();
                ("Favoris".into(), titles(ids.len()), ids)
            }
            Detail::History => {
                let ids = self.history_list();
                ("Écoutés récemment".into(), titles(ids.len()), ids)
            }
        }
    }

    /// Recalcule ce que montre l'écran courant (onglet ou vue détail).
    pub(super) fn refresh_list(&mut self) {
        let Some(ui) = self.ui() else { return };
        ui.set_tab(self.tab.index());
        // Vue détail : titre, sous-titre et morceaux, posés tout de suite.
        if let Some(detail) = self.detail {
            let (title, subtitle, ids) = self.detail_content(detail);
            self.tracks.set(&self.lib, ids);
            self.tracks.set_playing(self.now);
            ui.set_list_title(title);
            ui.set_list_subtitle(subtitle.into());
            ui.set_tracks_scroll(0.0);
        } else {
            // Onglet : chaque écran s'occupe de ses listes.
            match self.tab {
                Tab::Home => self.refresh_home(),
                Tab::Library => self.refresh_library(),
                Tab::Search => self.refresh_search(),
            }
        }
        ui.set_detail(self.detail.is_some());
    }
}
