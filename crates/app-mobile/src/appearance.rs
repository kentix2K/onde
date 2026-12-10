//! Apparence : thème courant et flou des barres flottantes.
//!
//! Les jetons de design vivent dans l'interface (`ui/theme.slint` : `Palette`, `Themes`,
//! `Theme`). Ici on choisit la palette, on dit si le flou est possible et voulu, on accorde la
//! barre d'état d'iOS au fond, et on garde les choix d'un lancement à l'autre
//! (`appearance.txt` dans le dossier de données).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::art::ArtStyle;
use crate::generated::{Appearance, MobileWindow, Theme, Themes};
use crate::platform;

/// Choix de l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    /// Nom de la palette (`Themes` dans `ui/theme.slint`).
    pub theme: String,
    /// Flou derrière la barre d'onglets et le mini-lecteur (iPhone seulement).
    pub blur: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: "Glace".into(),
            blur: true,
        }
    }
}

impl Prefs {
    fn file(data_dir: &Path) -> PathBuf {
        data_dir.join("appearance.txt")
    }

    /// Lit `appearance.txt` (valeurs par défaut s'il manque ou s'il est abîmé).
    pub fn load(data_dir: &Path) -> Prefs {
        let text = std::fs::read_to_string(Self::file(data_dir)).unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Prefs {
        let mut prefs = Prefs::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("theme", v)) if !v.trim().is_empty() => prefs.theme = v.trim().into(),
                Some(("blur", v)) => prefs.blur = v.trim() != "0",
                _ => {}
            }
        }
        prefs
    }

    fn to_text(&self) -> String {
        format!("theme={}\nblur={}\n", self.theme, u8::from(self.blur))
    }

    fn save(&self, data_dir: &Path) {
        // Écriture en arrière-plan (thread `persist`), jamais sur le thread UI.
        onde_appdata::persist::save(Self::file(data_dir), self.to_text().into_bytes());
    }

    /// Le thème a-t-il un fond sombre ? (barre d'état d'iOS en texte clair, clavier sombre.) À
    /// connaître avant la création de la fenêtre, donc sans lire la palette de l'interface.
    /// Minuit est sombre, Glace clair ; les autres thèmes sombres de la planche sont déjà
    /// nommés.
    pub fn dark_background(&self) -> bool {
        matches!(self.theme.as_str(), "Minuit" | "Synthwave" | "Forêt")
    }

    /// Ambiances des pochettes calculées pour ce thème (thème inconnu : celles de Glace).
    pub fn art_style(&self) -> ArtStyle {
        match self.theme.as_str() {
            "Minuit" => ArtStyle::MINUIT,
            _ => ArtStyle::GLACE,
        }
    }
}

/// Applique les choix à l'interface et branche les réglages d'apparence (`Appearance`).
pub fn init(ui: &MobileWindow, data_dir: &Path, prefs: Prefs) {
    apply(ui, &prefs);
    platform::follow_theme(ui, prefs.dark_background());
    let state = Rc::new(RefCell::new(prefs));
    let appearance = ui.global::<Appearance>();

    let (weak, dir, shared) = (ui.as_weak(), data_dir.to_path_buf(), state.clone());
    appearance.on_set_blur(move |on| {
        let mut prefs = shared.borrow_mut();
        prefs.blur = on;
        prefs.save(&dir);
        if let Some(ui) = weak.upgrade() {
            apply(&ui, &prefs);
        }
    });

    let (weak, dir) = (ui.as_weak(), data_dir.to_path_buf());
    appearance.on_set_theme(move |name| {
        let mut prefs = state.borrow_mut();
        prefs.theme = name.to_string();
        prefs.save(&dir);
        if let Some(ui) = weak.upgrade() {
            apply(&ui, &prefs);
            platform::set_status_bar(&ui, prefs.dark_background());
        }
        // Pochettes calculées : aux couleurs du nouveau thème.
        let style = prefs.art_style();
        drop(prefs);
        crate::app::with_app(|a| a.art_style_changed(style));
    });
}

fn apply(ui: &MobileWindow, prefs: &Prefs) {
    let theme = ui.global::<Theme>();
    theme.set_palette(
        ui.global::<Themes>()
            .invoke_named(prefs.theme.as_str().into()),
    );
    // Le flou d'arrière-plan n'existe qu'avec le rendu Skia (iPhone) ; le rendu logiciel de la
    // fenêtre de test dessinerait des barres transparentes sans flou.
    theme.set_blur_supported(cfg!(target_os = "ios"));
    theme.set_blur_enabled(prefs.blur);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip() {
        let p = Prefs {
            theme: "Minuit".into(),
            blur: false,
        };
        assert_eq!(Prefs::parse(&p.to_text()), p);
        assert!(p.dark_background());
        assert_eq!(p.art_style(), ArtStyle::MINUIT);
    }

    #[test]
    fn damaged_file_gives_defaults() {
        assert_eq!(Prefs::parse(""), Prefs::default());
        assert_eq!(
            Prefs::parse("n'importe quoi\ntheme=\nblur"),
            Prefs::default()
        );
        assert!(!Prefs::default().dark_background());
        assert_eq!(Prefs::default().art_style(), ArtStyle::GLACE);
    }
}
