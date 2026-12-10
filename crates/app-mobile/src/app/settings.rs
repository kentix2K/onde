//! Écran Réglages : analyse à nouveau de la bibliothèque, stockage occupé, version. Sous-module
//! de `app` : il agit sur l'état de l'appli ([`App`]) sans élargir ce que `app.rs` expose.
//!
//! - **Analyser à nouveau** : relance le scan (`App::start_scan`, thread de fond) ; un texte
//!   « En cours… » s'affiche dans la rangée, puis un toast donne le résultat.
//! - **Stockage** : la taille des dossiers d'onde se mesure sur un thread à un coup
//!   (`storage::measure`), à chaque ouverture de l'onglet et à la fin de chaque scan (donc après
//!   une synchro, qui en lance un). Aucune boucle, aucun timer.
//! - La synchronisation avec le PC garde ses données dans `SyncUi` : voir `app.rs`.

use slint::ComponentHandle;

use super::{App, post, with_app};
use crate::generated::{MobileWindow, SettingsState};
use crate::storage::{self, Usage};

/// État de l'écran, rangé dans [`App`].
#[derive(Default)]
pub(super) struct SettingsView {
    /// L'utilisateur a demandé une analyse : le prochain scan terminé le dit par un toast.
    rescan_asked: bool,
    /// Une mesure du stockage est en cours sur son thread.
    storage_busy: bool,
    /// Une nouvelle mesure a été demandée pendant la précédente.
    storage_again: bool,
}

impl SettingsView {
    /// Pose la version et branche les actions de l'écran.
    pub(super) fn new(ui: &MobileWindow) -> SettingsView {
        let state = ui.global::<SettingsState>();
        state.set_version(short_version(env!("CARGO_PKG_VERSION")).into());
        state.on_opened(|| with_app(|a| a.settings_opened()));
        state.on_rescan(|| with_app(|a| a.settings_rescan()));
        SettingsView::default()
    }
}

/// « 0.2.0 » → « 0.2 » (numéro affiché au pied des Réglages).
fn short_version(full: &str) -> String {
    full.split('.').take(2).collect::<Vec<_>>().join(".")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

impl App {
    /// L'onglet Réglages vient de s'afficher.
    pub(super) fn settings_opened(&mut self) {
        self.refresh_storage();
    }

    /// « Analyser à nouveau la bibliothèque ».
    pub(super) fn settings_rescan(&mut self) {
        if self.settings_view.rescan_asked {
            return;
        }
        self.settings_view.rescan_asked = true;
        if let Some(ui) = self.ui() {
            ui.global::<SettingsState>().set_scanning(true);
        }
        // Si un scan tourne déjà (démarrage, synchro), c'est lui qui répondra.
        self.start_scan();
    }

    /// Un scan vient de se terminer (la bibliothèque est déjà à jour dans [`App`]).
    pub(super) fn settings_scan_done(&mut self) {
        if self.settings_view.rescan_asked {
            self.settings_view.rescan_asked = false;
            if let Some(ui) = self.ui() {
                ui.global::<SettingsState>().set_scanning(false);
            }
            let n = self.lib.track_count();
            self.show_toast(&format!(
                "Bibliothèque analysée : {}",
                plural(n, "morceau", "morceaux")
            ));
        }
        self.refresh_storage();
    }

    /// Mesure le stockage sur un thread à un coup ; une demande reçue pendant une mesure en
    /// relance une seconde juste après (la première pourrait avoir lu des fichiers périmés).
    fn refresh_storage(&mut self) {
        if self.settings_view.storage_busy {
            self.settings_view.storage_again = true;
            return;
        }
        self.settings_view.storage_busy = true;
        let roots = vec![self.paths.music_dir.clone(), self.paths.data_dir.clone()];
        let device = self.paths.data_dir.clone();
        let spawned = std::thread::Builder::new()
            .name("onde-storage".into())
            .spawn(move || {
                let usage = storage::measure(&roots, &device);
                post(move |a| a.storage_measured(usage));
            });
        if spawned.is_err() {
            self.settings_view.storage_busy = false;
        }
    }

    fn storage_measured(&mut self, usage: Usage) {
        self.settings_view.storage_busy = false;
        if let Some(ui) = self.ui() {
            let state = ui.global::<SettingsState>();
            state.set_storage_text(format!("{} utilisés", storage::format_size(usage.used)).into());
            state.set_storage_ratio(usage.ratio());
        }
        if std::mem::take(&mut self.settings_view.storage_again) {
            self.refresh_storage();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_keeps_major_and_minor() {
        assert_eq!(short_version("0.2.0"), "0.2");
        assert_eq!(short_version("1.10.3"), "1.10");
        assert_eq!(short_version("3"), "3");
    }

    #[test]
    fn plural_agrees() {
        assert_eq!(plural(0, "morceau", "morceaux"), "0 morceau");
        assert_eq!(plural(1, "morceau", "morceaux"), "1 morceau");
        assert_eq!(plural(10007, "morceau", "morceaux"), "10007 morceaux");
    }
}
