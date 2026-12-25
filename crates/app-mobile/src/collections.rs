//! Collections montrées en lignes ou en cartes : favoris, playlists, albums, artistes,
//! dossiers. Un seul modèle sert à l'Accueil, à la Bibliothèque et à la Recherche ; textes et
//! images ne sont fabriqués que pour ce qui est à l'écran.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use onde_library::{AlbumId, Library};
use slint::{Model, ModelNotify, ModelTracker, SharedString};

use crate::browse::Group;
use crate::covers_ui::{CoverUi, MEDIUM, Subject};
use crate::generated::CollectionRow;
use crate::models::{or_unknown, titles};

/// Sorte d'une collection, telle que l'interface la rend (`CollectionRow.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Favorites,
    Playlist,
    Album,
    Artist,
    Folder,
}

impl Kind {
    pub fn from_index(i: i32) -> Kind {
        match i {
            1 => Kind::Playlist,
            2 => Kind::Album,
            3 => Kind::Artist,
            4 => Kind::Folder,
            _ => Kind::Favorites,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Favorites {
        tracks: usize,
    },
    /// `motif` : numéro de son image (`art::motif`), d'après sa place dans la liste.
    Playlist {
        id: u64,
        name: SharedString,
        tracks: usize,
        motif: u32,
    },
    Album(AlbumId),
    Artist(Group),
    Folder(Group),
}

impl Entry {
    fn subject(&self) -> Subject {
        match self {
            Entry::Favorites { .. } => Subject::Motif(0),
            Entry::Playlist { motif, .. } => Subject::Motif(*motif),
            Entry::Album(a) => Subject::Album(*a),
            Entry::Artist(g) | Entry::Folder(g) => Subject::Album(g.cover),
        }
    }

    /// (sorte, numéro, titre, sous-titre)
    fn describe(&self, lib: &Library) -> (Kind, i32, SharedString, String) {
        match self {
            Entry::Favorites { tracks } => (Kind::Favorites, 0, "Favoris".into(), titles(*tracks)),
            Entry::Playlist {
                id, name, tracks, ..
            } => (Kind::Playlist, *id as i32, name.clone(), titles(*tracks)),
            Entry::Album(a) => {
                let (title, artist) = lib
                    .album(*a)
                    .map_or(("", ""), |r| (lib.str(r.title), lib.str(r.artist)));
                let count = titles(lib.album_tracks(*a).len());
                let artist = or_unknown(artist, "Artiste inconnu");
                // Morceaux sans nom d'album : regroupés par artiste, c'est lui qu'on affiche.
                if title.is_empty() {
                    (Kind::Album, *a as i32, artist, count)
                } else {
                    let sub = format!("{artist} · {count}");
                    (Kind::Album, *a as i32, title.into(), sub)
                }
            }
            Entry::Artist(g) => {
                let name = lib.artists().get(g.id as usize).map_or(0, |a| a.name);
                let mut sub = titles(g.tracks as usize);
                if g.albums > 1 {
                    sub.push_str(&format!(" · {} albums", g.albums));
                }
                (
                    Kind::Artist,
                    g.id as i32,
                    or_unknown(lib.str(name), "Artiste inconnu"),
                    sub,
                )
            }
            Entry::Folder(g) => {
                // « Artiste / Album » : le dernier dossier en titre, ce qui précède ensuite.
                let count = titles(g.tracks as usize);
                let (title, sub) = match g.label.rsplit_once(" / ") {
                    Some((parent, name)) => (name, format!("{parent} · {count}")),
                    None => (g.label.as_str(), count),
                };
                (Kind::Folder, g.id as i32, title.into(), sub)
            }
        }
    }
}

pub struct CollectionsModel {
    lib: RefCell<Arc<Library>>,
    items: RefCell<Vec<Entry>>,
    covers: Rc<RefCell<CoverUi>>,
    notify: ModelNotify,
}

impl CollectionsModel {
    pub fn new(lib: Arc<Library>, covers: Rc<RefCell<CoverUi>>) -> Self {
        CollectionsModel {
            lib: RefCell::new(lib),
            items: RefCell::new(Vec::new()),
            covers,
            notify: ModelNotify::default(),
        }
    }

    /// Remplace la liste ; ne prévient l'interface que si quelque chose a changé.
    pub fn set(&self, lib: &Arc<Library>, items: Vec<Entry>) {
        let same = Arc::ptr_eq(&self.lib.borrow(), lib) && *self.items.borrow() == items;
        if same {
            return;
        }
        *self.lib.borrow_mut() = lib.clone();
        *self.items.borrow_mut() = items;
        self.notify.reset();
    }

    /// Une image vient d'arriver : les lignes qui la montrent sont à redessiner.
    pub fn image_changed(&self, subject: Subject) {
        for (row, item) in self.items.borrow().iter().enumerate() {
            if item.subject() == subject {
                self.notify.row_changed(row);
            }
        }
    }

    /// Images régénérées ou cache vidé : ce qui est à l'écran les redemande.
    pub fn covers_changed(&self) {
        self.notify.reset();
    }
}

impl Model for CollectionsModel {
    type Data = CollectionRow;
    fn row_count(&self) -> usize {
        self.items.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<CollectionRow> {
        let items = self.items.borrow();
        let item = items.get(row)?;
        let lib = self.lib.borrow();
        let (kind, id, title, subtitle) = item.describe(&lib);
        let cover = self
            .covers
            .borrow_mut()
            .request(&lib, item.subject(), MEDIUM);
        Some(CollectionRow {
            kind: kind as i32,
            id,
            title,
            subtitle: subtitle.into(),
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
    fn rows_name_their_collection() {
        let lib = onde_library::index::synthetic(50);
        let (kind, _, title, sub) = Entry::Favorites { tracks: 1 }.describe(&lib);
        assert_eq!(
            (kind, title.as_str(), sub.as_str()),
            (Kind::Favorites, "Favoris", "1 titre")
        );
        let folder = Entry::Folder(Group {
            id: 3,
            label: "Amber / 1960 - Nuit".into(),
            tracks: 4,
            albums: 0,
            cover: 0,
        });
        let (kind, id, title, sub) = folder.describe(&lib);
        assert_eq!((kind, id), (Kind::Folder, 3));
        assert_eq!(
            (title.as_str(), sub.as_str()),
            ("1960 - Nuit", "Amber · 4 titres")
        );
        let (kind, _, title, sub) = Entry::Album(0).describe(&lib);
        assert_eq!(kind, Kind::Album);
        assert!(!title.is_empty() && sub.contains("titre"));
        for k in [
            Kind::Favorites,
            Kind::Playlist,
            Kind::Album,
            Kind::Artist,
            Kind::Folder,
        ] {
            assert_eq!(Kind::from_index(k as i32), k);
        }
    }
}
