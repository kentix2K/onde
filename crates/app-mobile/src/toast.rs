//! Toast : confirmation discrète en bas de l'écran (« Ajouté à la file d'attente »...).
//!
//! L'interface (`Toast` dans `mobile.slint`) gère le fondu ; ici on pose le texte, on affiche,
//! et un `slint::Timer` **à un coup** masque la pastille au bout de 1,8 s (aucune boucle).
//! Un nouvel appel pendant qu'un toast est visible remplace le texte et relance la minuterie.

use std::time::Duration;

use slint::ComponentHandle;

use crate::generated::MobileWindow;

/// Durée d'affichage à pleine opacité (les fondus de 200 ms s'ajoutent de part et d'autre).
const SHOWN_FOR: Duration = Duration::from_millis(1800);

#[derive(Default)]
pub struct Toast {
    timer: slint::Timer,
}

impl Toast {
    /// Affiche `text`. `Timer::start` sur un timer déjà armé le remet à zéro : c'est ce qui
    /// « relance la minuterie » quand deux toasts se suivent.
    pub fn show(&self, ui: &MobileWindow, text: &str) {
        ui.set_toast_text(text.into());
        ui.set_toast_visible(true);
        let weak = ui.as_weak();
        self.timer
            .start(slint::TimerMode::SingleShot, SHOWN_FOR, move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_toast_visible(false);
                }
            });
    }
}
