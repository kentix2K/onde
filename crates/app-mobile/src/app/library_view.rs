//! Onglet Bibliothèque : vue (Titres, Albums, Artistes, Dossiers), ordre de tri, filtre du
//! champ de recherche, index alphabétique, sous-titre « X titres · X,X Go sur l'appareil ».
//! Sous-module de `app` : il agit sur l'état de l'appli ([`App`]).
//!
//! Les listes sont calculées par le thread `onde-browse` (`crate::browse`) : le thread UI ne
//! fait qu'envoyer la demande et poser le résultat dans les modèles. La dernière liste reçue
//! est gardée (4 octets par morceau) pour la remettre tout de suite en revenant d'une vue
//! détail, sans passer par une liste vide.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crossbeam_channel::Sender;
use onde_library::{AlbumId, Library, TrackId, TrackSort};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use super::nav::{Detail, Tab};
use super::{App, post, with_app};
use crate::browse::{self, Group, Items, ListQuery, Listing, Msg, Out, Places, Stats, View};
use crate::covers_ui::{CoverUi, SMALL};
use crate::generated::{GroupRow, LibraryState, LibraryUi, MobileWindow};
use crate::models::or_unknown;

/// En dessous de ce nombre d'éléments, l'index alphabétique n'est pas affiché (tout tient
/// presque à l'écran : il n'y a nulle part où sauter).
const INDEX_FROM: usize = 20;

/// Ordre « ajout récent » de la vue Titres (voir `View::sort_count`).
const SORT_TRACKS_ADDED: u8 = 4;

/// État de l'onglet, rangé dans [`App`].
pub(super) struct LibraryPane {
    view: View,
    /// Ordre de tri choisi pour chaque vue (numéro dans le menu de la vue).
    sorts: [u8; 4],
    filter: String,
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
    groups: Rc<GroupsModel>,
    letters: Rc<VecModel<i32>>,
    /// `library-view.txt` : vue et ordres de tri, gardés d'un lancement à l'autre.
    prefs_file: PathBuf,
}

/// Lit `library-view.txt` (`view=1`, `sort=0,2,0,1`) ; valeurs par défaut s'il manque ou
/// s'il est abîmé.
fn parse_prefs(text: &str) -> (View, [u8; 4]) {
    let (mut view, mut sorts) = (View::Tracks, [0u8; 4]);
    for line in text.lines() {
        match line.split_once('=') {
            Some(("view", v)) => view = View::from_index(v.trim().parse().unwrap_or(0)),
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

fn prefs_text(view: View, sorts: [u8; 4]) -> String {
    let sorts: Vec<String> = sorts.iter().map(u8::to_string).collect();
    format!("view={}\nsort={}\n", view.index(), sorts.join(","))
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
        let groups = Rc::new(GroupsModel::new(lib, covers, places));
        let letters = Rc::new(VecModel::default());
        let state = ui.global::<LibraryUi>();
        state.set_groups(ModelRc::from(groups.clone()));
        state.set_letter_rows(ModelRc::from(letters.clone()));
        state.on_set_sort(|sort| with_app(|a| a.set_library_sort(sort)));
        state.on_filter_changed(|text| with_app(|a| a.library_filter_changed(text.to_string())));
        state.on_open_group(|id| with_app(|a| a.open_group(id)));
        let shared = ui.global::<LibraryState>();
        shared.on_set_library_view(|view| with_app(|a| a.set_library_view(view)));
        shared.set_library_view(view.index() as i32);
        LibraryPane {
            view,
            sorts,
            filter: String::new(),
            tx,
            generation: 0,
            last: None,
            stats: None,
            index_replaced: false,
            keep_scroll_for: None,
            groups,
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
            sort: self.sorts[self.view.index()],
            filter: self.filter.trim().to_string(),
        }
    }

    /// La pochette d'un album vient d'arriver (lignes d'artistes et de dossiers).
    pub(super) fn album_changed(&self, album: AlbumId) {
        self.groups.album_changed(album);
    }

    /// Les pochettes ont été régénérées ou le cache vidé.
    pub(super) fn covers_changed(&self) {
        self.groups.notify.reset();
    }
}

/// « 10 007 » : milliers séparés par une espace insécable, comme on l'écrit en français.
pub(super) fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

/// « 3 titres », « 1 titre », « 10 007 titres ».
pub(super) fn titles(n: usize) -> String {
    format!(
        "{} {}",
        thousands(n),
        if n > 1 { "titres" } else { "titre" }
    )
}

/// Taille lisible, avec la virgule française : « 6,2 Go », « 850 Mo », « 12 Ko ».
pub(super) fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} Go", b / (KB * KB * KB)).replace('.', ",")
    } else if b >= KB * KB {
        format!("{:.0} Mo", b / (KB * KB))
    } else {
        format!("{:.0} Ko", b / KB)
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
                // Le segment « Dossiers » vient de disparaître sous nos pieds (bibliothèque
                // réduite à un seul dossier) : retour aux titres.
                if self.library.view == View::Folders && !self.has_folders() {
                    self.set_library_view(0);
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

    /// Sous-titre de l'onglet et présence du segment « Dossiers ».
    fn refresh_library_header(&self) {
        let Some(ui) = self.ui() else { return };
        let mut subtitle = titles(self.lib.track_count());
        if let Some(stats) = &self.library.stats
            && self.lib.track_count() > 0
        {
            subtitle.push_str(&format!(" · {} sur l'appareil", human_size(stats.bytes)));
        }
        let state = ui.global::<LibraryUi>();
        state.set_subtitle(subtitle.into());
        state.set_has_folders(self.has_folders());
    }

    /// Affiche l'onglet Bibliothèque : la dernière liste reçue si elle correspond encore à
    /// ce qui est demandé, sinon une liste vide le temps que le thread de calcul réponde
    /// (quelques millisecondes).
    pub(super) fn refresh_library(&mut self) {
        self.request_library(false);
    }

    /// `in_place` : la liste à l'écran est déjà celle de cette vue (le filtre ou le tri vient
    /// de changer) ; elle y reste jusqu'à l'arrivée de la nouvelle, au lieu d'un passage par
    /// une liste vide à chaque lettre tapée.
    fn request_library(&mut self, in_place: bool) {
        let Some(ui) = self.ui() else { return };
        let index_replaced = std::mem::take(&mut self.library.index_replaced);
        let query = self.library.query();
        let state = ui.global::<LibraryUi>();
        state.set_sort(i32::from(query.sort));
        state.set_filter(self.library.filter.as_str().into());
        self.refresh_library_header();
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
            match query.view {
                View::Tracks => self.tracks.set(&self.lib, Vec::new()),
                View::Albums => self.albums.set(&self.lib, Vec::new()),
                View::Artists | View::Folders => {
                    self.library.groups.set(&self.lib, query.view, Vec::new())
                }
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
        state.set_filtered(!listing.query.filter.is_empty());
        match &listing.items {
            Items::Tracks(ids) => {
                self.tracks.set(lib, ids.clone());
                self.tracks.set_playing(self.now);
            }
            Items::Albums(ids) => self.albums.set(lib, ids.clone()),
            Items::Groups(groups) => {
                self.library
                    .groups
                    .set(lib, listing.query.view, groups.clone())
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

    /// Contrôle segmenté : 0 titres, 1 albums, 2 artistes, 3 dossiers.
    pub fn set_library_view(&mut self, view: i32) {
        let mut view = View::from_index(view);
        if view == View::Folders && !self.has_folders() {
            view = View::Tracks;
        }
        self.library.view = view;
        self.library.save_prefs();
        if let Some(ui) = self.ui() {
            ui.global::<LibraryState>()
                .set_library_view(view.index() as i32);
        }
        if self.tab == Tab::Library && self.detail.is_none() {
            self.refresh_library();
        }
    }

    /// Menu du bouton de tri : numéro de l'ordre choisi pour la vue courante.
    pub fn set_library_sort(&mut self, sort: i32) {
        let view = self.library.view;
        let sort = u8::try_from(sort).unwrap_or(0).min(view.sort_count() - 1);
        self.library.sorts[view.index()] = sort;
        self.library.save_prefs();
        if self.tab == Tab::Library && self.detail.is_none() {
            self.request_library(true);
        }
    }

    /// Le texte du champ « Rechercher dans votre bibliothèque… » a changé.
    pub fn library_filter_changed(&mut self, text: String) {
        self.library.filter = text;
        if self.tab == Tab::Library && self.detail.is_none() {
            self.request_library(true);
        }
    }

    /// « Tout voir » d'« Ajoutés récemment » (Accueil) : l'onglet Bibliothèque, tous les
    /// titres, du plus récemment arrivé au plus ancien.
    pub fn show_recently_added(&mut self) {
        self.library.view = View::Tracks;
        self.library.sorts[View::Tracks.index()] = SORT_TRACKS_ADDED;
        self.library.filter.clear();
        self.library.save_prefs();
        if let Some(ui) = self.ui() {
            ui.global::<LibraryState>().set_library_view(0);
        }
        self.select_tab(Tab::Library.index());
    }

    /// Toucher un artiste ou un dossier : la liste de ses morceaux.
    pub fn open_group(&mut self, id: i32) {
        let id = id.max(0) as u32;
        self.open_detail(match self.library.view {
            View::Folders => Detail::Folder(id),
            _ => Detail::Artist(id),
        });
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
        browse::folder_label(self.lib.folder_path(folder), &self.library.groups.places)
    }
}

/// Lignes d'artistes ou de dossiers. Les textes et les pochettes ne sont fabriqués que pour
/// les lignes à l'écran.
pub(super) struct GroupsModel {
    lib: RefCell<Arc<Library>>,
    view: Cell<View>,
    items: RefCell<Vec<Group>>,
    covers: Rc<RefCell<CoverUi>>,
    places: Places,
    notify: ModelNotify,
}

impl GroupsModel {
    pub(super) fn new(lib: Arc<Library>, covers: Rc<RefCell<CoverUi>>, places: Places) -> Self {
        GroupsModel {
            lib: RefCell::new(lib),
            view: Cell::new(View::Artists),
            items: RefCell::new(Vec::new()),
            covers,
            places,
            notify: ModelNotify::default(),
        }
    }

    pub(super) fn set(&self, lib: &Arc<Library>, view: View, items: Vec<Group>) {
        *self.lib.borrow_mut() = lib.clone();
        self.view.set(view);
        *self.items.borrow_mut() = items;
        self.notify.reset();
    }

    pub(super) fn album_changed(&self, album: AlbumId) {
        let items = self.items.borrow();
        for (row, g) in items.iter().enumerate() {
            if g.cover == album {
                self.notify.row_changed(row);
            }
        }
    }

    pub(super) fn reset(&self) {
        self.notify.reset();
    }
}

impl Model for GroupsModel {
    type Data = GroupRow;
    fn row_count(&self) -> usize {
        self.items.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<GroupRow> {
        let items = self.items.borrow();
        let g = items.get(row)?;
        let lib = self.lib.borrow();
        let (title, subtitle): (SharedString, String) = if self.view.get() == View::Folders {
            // « Artiste / Album » : le dernier dossier en titre, ce qui précède en sous-titre.
            match g.label.rsplit_once(" / ") {
                Some((parent, name)) => (
                    name.into(),
                    format!("{parent} · {}", titles(g.tracks as usize)),
                ),
                None => (g.label.as_str().into(), titles(g.tracks as usize)),
            }
        } else {
            let name = lib.artists().get(g.id as usize).map_or(0, |a| a.name);
            let albums = if g.albums > 1 {
                format!(" · {} albums", g.albums)
            } else {
                String::new()
            };
            (
                or_unknown(lib.str(name), "Artiste inconnu"),
                format!("{}{albums}", titles(g.tracks as usize)),
            )
        };
        let cover = self.covers.borrow_mut().get(&lib, g.cover, SMALL);
        Some(GroupRow {
            id: g.id as i32,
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
    fn prefs_round_trip_and_survive_damage() {
        let text = prefs_text(View::Artists, [4, 2, 1, 0]);
        assert_eq!(parse_prefs(&text), (View::Artists, [4, 2, 1, 0]));
        assert_eq!(parse_prefs(""), (View::Tracks, [0; 4]));
        // Valeurs hors limites ou illisibles : ramenées à ce qui existe.
        assert_eq!(
            parse_prefs("view=9\nsort=99,x,7\nn'importe quoi"),
            (View::Tracks, [4, 0, 1, 0])
        );
    }

    #[test]
    fn numbers_and_sizes_read_like_french() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1248), "1\u{a0}248");
        assert_eq!(thousands(10_007), "10\u{a0}007");
        assert_eq!(thousands(1_234_567), "1\u{a0}234\u{a0}567");
        assert_eq!(titles(1), "1 titre");
        assert_eq!(titles(0), "0 titre");
        assert_eq!(titles(1248), "1\u{a0}248 titres");
        assert_eq!(human_size(6_657_199_309), "6,2 Go");
        assert_eq!(human_size(891_289_600), "850 Mo");
        assert_eq!(human_size(12 * 1024), "12 Ko");
        assert_eq!(human_size(0), "0 Ko");
    }
}
