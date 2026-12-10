//! Petits services du système qui n'existent que sur le téléphone. Pour l'instant : le
//! retour haptique des gestes (léger coup du moteur de vibration quand un balayage franchit
//! son seuil, ou quand on saisit un morceau dans la file d'attente).
//!
//! - **iPhone** : `UIImpactFeedbackGenerator` d'UIKit, style léger. Le système ignore l'appel
//!   si le téléphone n'a pas de moteur haptique ou si l'utilisateur a coupé les vibrations.
//! - **PC** (fenêtre de test) : rien.

use slint::ComponentHandle;

use crate::generated::{Gesture, MobileWindow};

/// Relie les gestes de l'interface au système.
pub fn wire_gestures(ui: &MobileWindow) {
    let gesture = ui.global::<Gesture>();
    gesture.on_haptic_prepare(imp::haptic_prepare);
    gesture.on_haptic(imp::haptic);
    // Fenêtre de test : `ONDE_MOBILE_TOUCH=1` fait défiler les listes à la souris comme au
    // doigt, pour reproduire sur PC les conflits entre défilement et balayage d'une ligne.
    #[cfg(not(target_os = "ios"))]
    gesture.set_pan_with_mouse(std::env::var_os("ONDE_MOBILE_TOUCH").is_some());
}

#[cfg(target_os = "ios")]
mod imp {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_ui_kit::{UIImpactFeedbackGenerator, UIImpactFeedbackStyle};

    thread_local! {
        /// Générateur gardé d'un geste à l'autre (le créer à chaque fois ajouterait du délai).
        static LIGHT: RefCell<Option<Retained<UIImpactFeedbackGenerator>>> =
            const { RefCell::new(None) };
    }

    fn with_generator(f: impl FnOnce(&UIImpactFeedbackGenerator)) {
        // UIKit ne s'utilise que sur le thread principal ; c'est celui de l'interface.
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        LIGHT.with(|slot| {
            let mut slot = slot.borrow_mut();
            let generator = slot.get_or_insert_with(|| {
                // `initWithStyle:` est marqué obsolète au profit d'une variante attachée à une
                // `UIView`, que Slint ne nous donne pas ; il fonctionne toujours (iOS 10 à 26).
                #[allow(deprecated)]
                UIImpactFeedbackGenerator::initWithStyle(
                    UIImpactFeedbackGenerator::alloc(mtm),
                    UIImpactFeedbackStyle::Light,
                )
            });
            f(generator);
        });
    }

    /// Début d'un geste : le moteur haptique se réveille (il lui faut quelques dizaines de
    /// millisecondes), pour que le coup tombe pile au franchissement du seuil. Le système
    /// le rendort tout seul après quelques secondes.
    pub fn haptic_prepare() {
        with_generator(|g| g.prepare());
    }

    /// Léger coup.
    pub fn haptic() {
        with_generator(|g| g.impactOccurred());
    }
}

#[cfg(not(target_os = "ios"))]
mod imp {
    pub fn haptic_prepare() {}

    pub fn haptic() {}
}
