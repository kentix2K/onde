//! Petits services du système qui n'existent que sur le téléphone : le retour haptique
//! (léger coup du moteur de vibration quand un balayage franchit son seuil, quand on saisit
//! un morceau dans la file d'attente, ou sur une action importante : lecture / pause,
//! changement d'onglet, favori, interrupteur), la couleur du texte de la barre d'état et
//! l'apparence claire ou sombre de ce que dessine le système (clavier), accordées au thème.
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
    // Fenêtre de test : `ONDE_MOBILE_SAFE=59,34` reproduit les marges du système d'un iPhone
    // (haut, bas, en points), pour comparer les captures aux maquettes.
    #[cfg(not(target_os = "ios"))]
    if let Some((top, bottom)) = std::env::var("ONDE_MOBILE_SAFE").ok().and_then(|v| {
        let (top, bottom) = v.split_once(',')?;
        Some((
            top.trim().parse::<f32>().ok()?,
            bottom.trim().parse::<f32>().ok()?,
        ))
    }) {
        ui.set_test_safe_top(top);
        ui.set_test_safe_bottom(bottom);
    }
}

/// Barre d'état d'iOS (heure, réseau, batterie), à appeler **avant** de créer la fenêtre :
/// texte sombre sur un thème clair, clair sur un thème sombre. Sans cela, le contrôleur de
/// vue de winit suit le mode clair / sombre du téléphone (`UIStatusBarStyleDefault`) : texte
/// blanc sur notre fond clair quand l'iPhone est en mode sombre. Rien à faire sur PC.
pub fn prepare_status_bar(dark_background: bool) {
    imp::prepare_status_bar(dark_background);
}

/// Même réglage une fois la fenêtre créée (changement de thème, sans redémarrage), et
/// apparence claire ou sombre de ce que dessine le système (clavier).
pub fn set_status_bar(ui: &MobileWindow, dark_background: bool) {
    imp::set_status_bar(ui, dark_background);
}

/// Au démarrage : dès que le système a créé la fenêtre, lui donne l'apparence claire ou sombre
/// du thème (clavier). La barre d'état, elle, est déjà réglée par [`prepare_status_bar`]. Rien
/// à faire sur PC.
pub fn follow_theme(ui: &MobileWindow, dark_background: bool) {
    imp::follow_theme(ui, dark_background);
}

#[cfg(target_os = "ios")]
mod imp {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
    use objc2_ui_kit::{UIImpactFeedbackGenerator, UIImpactFeedbackStyle};
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::platform::ios::{
        StatusBarStyle, WindowAttributesExtIOS, WindowExtIOS,
    };
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::winit::window::Window;

    fn status_bar_style(dark_background: bool) -> StatusBarStyle {
        if dark_background {
            StatusBarStyle::LightContent
        } else {
            StatusBarStyle::DarkContent
        }
    }

    /// Le style est donné à winit avec les attributs de la fenêtre : son contrôleur de vue
    /// le rend ensuite à UIKit (`preferredStatusBarStyle`).
    pub fn prepare_status_bar(dark_background: bool) {
        let selected = slint::BackendSelector::new()
            .with_winit_window_attributes_hook(move |attributes| {
                attributes.with_preferred_status_bar_style(status_bar_style(dark_background))
            })
            .select();
        if let Err(e) = selected {
            crate::diag::log(format!("barre d'état : réglage impossible ({e})"));
        }
    }

    /// winit met le style de côté puis demande à UIKit de relire `preferredStatusBarStyle`
    /// (`setNeedsStatusBarAppearanceUpdate`) : le texte de la barre d'état change tout de suite.
    pub fn set_status_bar(ui: &crate::generated::MobileWindow, dark_background: bool) {
        ui.window().with_winit_window(|window| {
            window.set_preferred_status_bar_style(status_bar_style(dark_background));
            set_interface_style(window, dark_background);
        });
    }

    pub fn follow_theme(ui: &crate::generated::MobileWindow, dark_background: bool) {
        let weak = ui.as_weak();
        // La fenêtre du système n'existe qu'une fois la boucle d'événements lancée : la tâche
        // attend sa création (sans timer ni polling), puis se termine.
        let spawned = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Ok(window) = ui.window().winit_window().await {
                set_interface_style(&window, dark_background);
            }
        });
        if let Err(e) = spawned {
            crate::diag::log(format!("apparence du système : réglage impossible ({e})"));
        }
    }

    /// Apparence claire ou sombre imposée à la fenêtre (`overrideUserInterfaceStyle`) : le
    /// clavier du système suit le thème de l'appli, et non le mode clair / sombre du téléphone.
    /// winit n'a pas ce réglage sur iOS (`Window::set_theme` y est sans effet) : on passe par
    /// la vue UIKit de la fenêtre.
    fn set_interface_style(window: &Window, dark_background: bool) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::UiKit(handle) = handle.as_raw() else {
            return;
        };
        let view = handle.ui_view.as_ptr().cast::<AnyObject>();
        // `UIUserInterfaceStyle` (un `NSInteger`) : 1 = clair, 2 = sombre.
        let style: isize = if dark_background { 2 } else { 1 };
        // SAFETY: `ui_view` est la `UIView` de la fenêtre winit, vivante tant que `window`
        // existe ; on est sur le thread principal (celui de l'interface), le seul où UIKit
        // s'utilise. `-[UIView window]` rend la `UIWindow` qui la contient (ou nil), et
        // `-[UIView setOverrideUserInterfaceStyle:]` (iOS 13+, hérité par `UIWindow`) prend un
        // `NSInteger` et ne rend rien.
        unsafe {
            let host: *mut AnyObject = msg_send![view, window];
            let target = if host.is_null() { view } else { host };
            let _: () = msg_send![target, setOverrideUserInterfaceStyle: style];
        }
    }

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
    pub fn prepare_status_bar(_dark_background: bool) {}

    pub fn set_status_bar(_ui: &crate::generated::MobileWindow, _dark_background: bool) {}

    pub fn follow_theme(_ui: &crate::generated::MobileWindow, _dark_background: bool) {}

    pub fn haptic_prepare() {}

    pub fn haptic() {}
}
