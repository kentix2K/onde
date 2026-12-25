//! Onglet Bibliothèque : vue (Tout, Albums, Playlists, Titres, Artistes, Dossiers), ordre de
//! tri, index alphabétique, actions sur une collection (ouvrir, lire, ajouter à la file).
//! Sous-module de `app` : il agit sur l'état de l'appli ([`App`]).
//!
//! Les listes triées sont calculées par le thread `onde-browse` (`crate::browse`) : le thread
//! UI ne fait qu'envoyer la demande et poser le résultat dans les modèles. La dernière liste
//! reçue est gardée (4 octets par morceau) pour la remettre tout de suite en revenant d'une vue
//! détail, sans passer par une liste vide. « Tout » et « Playlists » se remplissent sur-le-champ.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crossbeam_channel::Sender;
use onde_library::{Library, TrackId, TrackSort};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::nav::{Detail, Tab};
use super::{App, post, with_app};
use crate::browse::{self, Items, ListQuery, Listing, Msg, Out, Places, Stats, View};
use crate::collections::{CollectionsModel, Entry, Kind};
use crate::covers_ui::CoverUi;
use crate::generated::{LibraryState, LibraryUi, MobileWindow};
use crate::models::titles;

/// En dessous de ce nombre d'éléments, l'index alphabétique n'est pas affiché (tout tient
/// presque à l'écran : il n'y a nulle part où sauter).
const INDEX_FROM: usize = 20;

/// Ordre « ajout récent » de la vue Titres (voir `View::sort_count`).
const SORT_TRACKS_ADDED: u8 = 4;

/// État de l'onglet, rangé dans [`App`].
pub(super) struct LibraryPane {
    view: View,
    /// Ordre de tri choisi pour chaque vue qui se trie (numéro dans le menu de la vue).
    sorts: [u8; 4],
    tx: Sender<Msg>,
    /// Numéro de la dernière demande de liste (une réponse plus ancienne est ignorée).
    generation: u64,
    /// Dernière liste reçue, et l'index pour lequel elle a été calculée.
    last: Option<(Arc<Library>, Listing)>,
    /// Chiffres de la bibliothèque courante (taille, dossiers).
    stats: Option<Stats>,
    /// L'index vient d'être remplacé pendant que l'onglet était affiché : la liste en place
    /// reste à l'écran, à sa position, jusqu'à l'arrivée de la nouvelle.
    index_replaced: bool,
    /// Numéro de la demande dont la réponse ne doit pas faire remonter la liste (voir
    /// `index_replaced`).
    keep_scroll_for: Option<u64>,
    pub(super) collections: Rc<CollectionsModel>,
    places: Places,
    letters: Rc<VecModel<i32>>,
    /// `library-view.txt` : vue et ordres de tri, gardés d'un lancement à l'autre.
    prefs_file: PathBuf,
}

/// Lit `library-view.txt` (`show=4`, `sort=0,2,0,1`) ; valeurs par défaut (« Tout », tri par
/// nom) s'il manque ou s'il est abîmé. La ligne `view=` des versions 0.2 est ignorée : la vue
/// « Tout » n'existait pas.
fn parse_prefs(text: &str) -> (View, [u8; 4]) {
    let (mut view, mut sorts) = (View::All, [0u8; 4]);
    for line in text.lines() {
        match line.split_once('=') {
            Some(("show", v)) => {
                view = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|i| (0..=5).contains(i))
                    .map_or(View::All, View::from_index);
            }
            Some(("sort", v)) => {
                for (slot, part) in sorts.iter_mut().zip(v.split(',')) {
                    *slot = part.trim().parse().unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    for (i, slot) in sorts.iter_mut().enumerate() {
        *slot = (*slot).min(View::from_index(i as i32).sort_count() - 1);
    }
    (view, sorts)
}

/// Défilement des pastilles qui montre celle de `view` (en points).
fn chips_scroll(view: View) -> f32 {
    match view {
        View::Tracks => -90.0,
        View::Artists | View::Folders => -150.0,
        View::All | View::Albums | View::Playlists => 0.0,
    }
}

fn prefs_text(view: View, sorts: [u8; 4]) -> String {
    let sorts: Vec<String> = sorts.iter().map(u8::to_string).collect();
    format!("show={}\nsort={}\n", view.index(), sorts.join(","))
}

impl LibraryPane {
    /// Démarre le thread de calcul, crée les modèles et branche les actions de l'écran.
    pub(super) fn new(
        ui: &MobileWindow,
        lib: Arc<Library>,
        covers: Rc<RefCell<CoverUi>>,
        places: Places,
        data_dir: &Path,
    ) -> LibraryPane {
        let prefs_file = data_dir.join("library-view.txt");
        let (view, sorts) = parse_prefs(&std::fs::read_to_string(&prefs_file).unwrap_or_default());
        let tx = browse::spawn(places.clone(), |out| post(move |a| a.browse_done(out)));
        let collections = Rc::new(CollectionsModel::new(lib, covers));
        let letters = Rc::new(VecModel::default());
        let state = ui.global::<LibraryUi>();
        state.set_collections(ModelRc::from(collections.clone()));
        state.set_letter_rows(ModelRc::from(letters.clone()));
        state.on_set_sort(|sort| with_app(|a| a.set_library_sort(sort)));
        state.on_set_view(|view| with_app(|a| a.set_library_view(view)));
        state.set_view(view.index() as i32);
        state.set_chips_scroll(chips_scroll(view));
        let shared = ui.global::<LibraryState>();
        shared.on_open_collection(|kind, id| {
            with_app(|a| a.open_collection(Kind::from_index(kind), id))
        });
        shared.on_play_collection(|kind, id, shuffled| {
            with_app(|a| a.play_collection(Kind::from_index(kind), id, shuffled))
        });
        shared.on_queue_collection(|kind, id| {
            with_app(|a| a.queue_collection(Kind::from_index(kind), id))
        });
        LibraryPane {
            view,
            sorts,
            tx,
            generation: 0,
            last: None,
            stats: None,
            index_replaced: false,
            keep_scroll_for: None,
            collections,
            places,
            letters,
            prefs_file,
        }
    }

    /// Note la vue et les ordres de tri (écriture par le thread `persist`).
    fn save_prefs(&self) {
        onde_appdata::persist::save(
            self.prefs_file.clone(),
            prefs_text(self.view, self.sorts).into_bytes(),
        );
    }

    fn query(&self) -> ListQuery {
        ListQuery {
            view: self.view,
            sort: self.sorts.get(self.view.index()).copied().unwrap_or(0),
        }
    }
}

impl App {
    /// Nouvel index : les chiffres et les listes calculés pour l'ancien ne valent plus.
    pub(super) fn library_changed(&mut self) {
        self.library.index_replaced =
            self.library.last.is_some() && self.tab == Tab::Library && self.detail.is_none();
        self.library.last = None;
        self.library.stats = None;
        let _ = self.library.tx.send(Msg::Stats(self.lib.clone()));
        self.refresh_library_header();
    }

    /// Résultat du thread `onde-browse`.
    pub fn browse_done(&mut self, out: Out) {
        match out {
            Out::Stats(lib, stats) => {
                if !Arc::ptr_eq(&lib, &self.lib) {
                    return;
                }
                self.set_recent_added(&lib, stats.recent_albums.clone());
                self.library.stats = Some(stats);
                self.refresh_library_header();
                // La pastille « Dossiers » vient de disparaître sous nos pieds (bibliothèque
                // réduite à un seul dossier) : retour à « Tout ».
                if self.library.view == View::Folders && !self.has_folders() {
                    self.set_library_view(View::All.index() as i32);
                }
            }
            Out::List(generation, lib, listing) => {
                if generation != self.library.generation || !Arc::ptr_eq(&lib, &self.lib) {
                    return;
                }
                let keep_scroll = self.library.keep_scroll_for.take() == Some(generation);
                self.library.last = Some((lib, listing));
                if self.tab == Tab::Library && self.detail.is_none() {
                    self.show_library_listing(keep_scroll);
                }
            }
        }
    }

    /// Le regroupement par dossier a un sens : la musique est rangée dans au moins deux
    /// dossiers. (La musique reçue du PC arrive à plat dans un seul dossier ; seuls des
    /// fichiers copiés à la main dans des sous-dossiers en créent d'autres.)
    fn has_folders(&self) -> bool {
        self.library.stats.as_ref().is_some_and(|s| s.folders >= 2)
    }

    /// Présence de la pastille « Dossiers ».
    fn refresh_library_header(&self) {
        if let Some(ui) = self.ui() {
            ui.global::<LibraryUi>().set_has_folders(self.has_folders());
        }
    }

    /// Les favoris, puis les playlists.
    pub(super) fn own_collections(&self) -> Vec<Entry> {
        let mut items = vec![Entry::Favorites {
            tracks: self.favorite_tracks().len(),
        }];
        items.extend(
            self.user
                .playlists
                .all()
                .iter()
                .enumerate()
                .map(|(i, p)| Entry::Playlist {
                    id: p.id,
                    name: p.name.as_str().into(),
                    tracks: p.items.len(),
                    motif: i as u32 + 1,
                }),
        );
        items
    }

    /// Les playlists ou les favoris ont changé : les vues qui les montrent se mettent à jour,
    /// sans remonter.
    pub(super) fn own_collections_changed(&mut self) {
        self.refresh_home_collections();
        if self.tab == Tab::Library
            && self.detail.is_none()
            && matches!(self.library.view, View::All | View::Playlists)
        {
            self.show_own_collections(true);
        }
    }

    /// Vues « Tout » et « Playlists » : rien à calculer, elles sont posées tout de suite.
    fn show_own_collections(&self, keep_scroll: bool) {
        let Some(ui) = self.ui() else { return };
        let mut items = self.own_collections();
        if self.library.view == View::All {
            items.extend(self.lib.albums_by_title().iter().map(|&a| Entry::Album(a)));
        }
        let state = ui.global::<LibraryUi>();
        state.set_count(items.len() as i32);
        state.set_loading(false);
        state.set_index_shown(false);
        self.library.collections.set(&self.lib, items);
        if !keep_scroll && !self.scroll_restore {
            state.set_list_scroll(0.0);
        }
    }

    /// Affiche l'onglet Bibliothèque : la dernière liste reçue si elle correspond encore à
    /// ce qui est demandé, sinon une liste vide le temps que le thread de calcul réponde
    /// (quelques millisecondes).
    pub(super) fn refresh_library(&mut self) {
        self.request_library(false);
    }

    /// `in_place` : la liste à l'écran est déjà celle de cette vue (le tri vient de changer) ;
    /// elle y reste jusqu'à l'arrivée de la nouvelle, au lieu de passer par une liste vide.
    fn request_library(&mut self, in_place: bool) {
        let Some(ui) = self.ui() else { return };
        let index_replaced = std::mem::take(&mut self.library.index_replaced);
        let query = self.library.query();
        let state = ui.global::<LibraryUi>();
        state.set_sort(i32::from(query.sort));
        self.refresh_library_header();
        if matches!(query.view, View::All | View::Playlists) {
            // Une réponse encore en route pour la vue précédente sera ignorée.
            self.library.generation += 1;
            self.show_own_collections(index_replaced);
            return;
        }
        let fresh = self
            .library
            .last
            .as_ref()
            .is_some_and(|(lib, l)| Arc::ptr_eq(lib, &self.lib) && l.query == query);
        if fresh {
            self.show_library_listing(false);
            return;
        }
        // Rien à montrer tout de suite : on retire ce que les modèles contenaient (les
        // morceaux d'une vue détail, la liste d'une autre vue). Sauf si la liste affichée
        // est déjà celle de cette vue : elle reste en place en attendant.
        if !(in_place || index_replaced) {
            if query.view == View::Tracks {
                self.tracks.set(&self.lib, Vec::new());
            } else {
                self.library.collections.set(&self.lib, Vec::new());
            }
            state.set_index_shown(false);
            state.set_count(0);
            state.set_loading(true);
            ui.set_tracks_scroll(0.0);
            state.set_list_scroll(0.0);
        }
        self.library.generation += 1;
        self.library.keep_scroll_for = index_replaced.then_some(self.library.generation);
        let _ = self.library.tx.send(Msg::List {
            generation: self.library.generation,
            lib: self.lib.clone(),
            query,
        });
    }

    /// Pose la dernière liste reçue dans les modèles de l'interface. `keep_scroll` : la liste
    /// ne remonte pas (elle remplace la même liste, calculée pour l'index précédent).
    fn show_library_listing(&self, keep_scroll: bool) {
        let Some(ui) = self.ui() else { return };
        let Some((lib, listing)) = self.library.last.as_ref() else {
            return;
        };
        let state = ui.global::<LibraryUi>();
        state.set_count(listing.items.len() as i32);
        state.set_loading(false);
        match &listing.items {
            Items::Tracks(ids) => {
                self.tracks.set(lib, ids.clone());
                self.tracks.set_playing(self.now);
            }
            Items::Albums(ids) => self
                .library
                .collections
                .set(lib, ids.iter().map(|&a| Entry::Album(a)).collect()),
            Items::Groups(groups) => {
                let entry = if listing.query.view == View::Folders {
                    Entry::Folder
                } else {
                    Entry::Artist
                };
                self.library
                    .collections
                    .set(lib, groups.iter().cloned().map(entry).collect());
            }
        }
        let letters = listing
            .letters
            .filter(|_| listing.items.len() >= INDEX_FROM);
        self.library.letters.set_vec(
            letters
                .map(|rows| rows.iter().map(|&r| r as i32).collect::<Vec<i32>>())
                .unwrap_or_default(),
        );
        state.set_index_shown(letters.is_some());
        if self.scroll_restore {
            // Retour d'une vue détail : la liste des morceaux, que la vue détail a fait
            // défiler, retrouve sa position (les autres listes ont gardé la leur).
            if listing.query.view == View::Tracks {
                ui.set_tracks_scroll(self.scroll_saved);
            }
        } else if !keep_scroll {
            ui.set_tracks_scroll(0.0);
            state.set_list_scroll(0.0);
        }
    }

    /// Pastille touchée (numéros de [`View`]).
    pub fn set_library_view(&mut self, view: i32) {
        let mut view = View::from_index(view);
        if view == View::Folders && !self.has_folders() {
            view = View::All;
        }
        self.library.view = view;
        self.library.save_prefs();
        if let Some(ui) = self.ui() {
            ui.global::<LibraryUi>().set_view(view.index() as i32);
        }
        if self.tab == Tab::Library && self.detail.is_none() {
            self.refresh_library();
        }
    }

    /// Menu du bouton de tri : numéro de l'ordre choisi pour la vue courante.
    pub fn set_library_sort(&mut self, sort: i32) {
        let view = self.library.view;
        let sort = u8::try_from(sort).unwrap_or(0).min(view.sort_count() - 1);
        let Some(slot) = self.library.sorts.get_mut(view.index()) else {
            return; // « Tout » et « Playlists » ne se trient pas
        };
        *slot = sort;
        self.library.save_prefs();
        if self.tab == Tab::Library && self.detail.is_none() {
            self.request_library(true);
        }
    }

    /// Ouvre l'onglet Bibliothèque sur une vue.
    fn show_library(&mut self, view: View) {
        self.library.view = view;
        self.library.save_prefs();
        if let Some(ui) = self.ui() {
            let state = ui.global::<LibraryUi>();
            state.set_view(view.index() as i32);
            // Les premières pastilles sont « Tout », « Albums », « Playlists » ; « Titres »
            // est juste après le bord de l'écran.
            state.set_chips_scroll(chips_scroll(view));
        }
        self.select_tab(Tab::Library.index());
    }

    /// « Tout voir » d'« Ajoutés récemment » (Accueil) : tous les titres, du plus récemment
    /// arrivé au plus ancien.
    pub fn show_recently_added(&mut self) {
        self.library.sorts[View::Tracks.index()] = SORT_TRACKS_ADDED;
        self.show_library(View::Tracks);
    }

    /// « Tout voir » des playlists (Accueil).
    pub fn show_playlists(&mut self) {
        self.show_library(View::Playlists);
    }

    // ------------------------------------------------------------------ une collection

    fn detail_of(kind: Kind, id: i32) -> Detail {
        let n = id.max(0) as u32;
        match kind {
            Kind::Favorites => Detail::Favorites,
            Kind::Playlist => Detail::Playlist(u64::from(n)),
            Kind::Album => Detail::Album(n),
            Kind::Artist => Detail::Artist(n),
            Kind::Folder => Detail::Folder(n),
        }
    }

    pub fn open_collection(&mut self, kind: Kind, id: i32) {
        self.open_detail(Self::detail_of(kind, id));
    }

    /// Lit une collection sans l'ouvrir ; `shuffled` : active la lecture aléatoire.
    pub fn play_collection(&mut self, kind: Kind, id: i32, shuffled: bool) {
        let (_, _, ids) = self.detail_content(Self::detail_of(kind, id));
        if shuffled && !ids.is_empty() && !self.queue.shuffle() {
            self.toggle_shuffle();
        }
        self.play_list(ids);
    }

    /// Ajoute une collection à la fin de la file d'attente.
    pub fn queue_collection(&mut self, kind: Kind, id: i32) {
        let (_, _, ids) = self.detail_content(Self::detail_of(kind, id));
        if ids.is_empty() {
            return;
        }
        let count = ids.len();
        if self.queue.is_empty() {
            self.play_list(ids);
        } else {
            for id in ids {
                self.queue.enqueue(id);
            }
            self.sync_next();
            self.refresh_queue_view();
        }
        self.show_toast(&format!(
            "{} ajouté{} à la file d'attente",
            titles(count),
            if count > 1 { "s" } else { "" }
        ));
    }

    /// Morceaux d'un artiste : ses albums par année, dans l'ordre des pistes.
    pub(super) fn artist_tracks(&self, artist: u32) -> Vec<TrackId> {
        let Some(rec) = self.lib.artists().get(artist as usize) else {
            return Vec::new();
        };
        self.lib
            .sorted(TrackSort::Artist)
            .iter()
            .copied()
            .filter(|&id| self.lib.track(id).is_some_and(|t| t.artist == rec.name))
            .collect()
    }

    /// Morceaux d'un dossier, par album puis par piste.
    pub(super) fn folder_tracks(&self, folder: u32) -> Vec<TrackId> {
        self.lib
            .sorted(TrackSort::Album)
            .iter()
            .copied()
            .filter(|&id| self.lib.track(id).is_some_and(|t| t.folder == folder))
            .collect()
    }

    /// Nom affiché d'un dossier.
    pub(super) fn folder_name(&self, folder: u32) -> String {
        browse::folder_label(self.lib.folder_path(folder), &self.library.places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_survive_damage() {
        let text = prefs_text(View::Artists, [4, 2, 1, 0]);
        assert_eq!(parse_prefs(&text), (View::Artists, [4, 2, 1, 0]));
        assert_eq!(parse_prefs(""), (View::All, [0; 4]));
        // Fichier de la version 0.2 : les tris sont gardés, la vue par défaut est « Tout ».
        assert_eq!(
            parse_prefs("view=0\nsort=4,0,0,0\n"),
            (View::All, [4, 0, 0, 0])
        );
        // Valeurs hors limites ou illisibles : ramenées à ce qui existe.
        assert_eq!(
            parse_prefs("show=9\nsort=99,x,7\nn'importe quoi"),
            (View::All, [4, 0, 1, 0])
        );
    }
}
