//! Vérifie le dialogue avec le service d'Apple : s'abonne aux branchements et affiche les
//! iPhone vus pendant quelques secondes.
//! `cargo run --release -p onde-sync --example usb_probe`

fn main() {
    match onde_sync::usbmux::Listener::start() {
        Ok(mut l) => {
            println!("service Apple joint : abonnement accepté");
            if let Ok(closer) = l.closer() {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    let _ = closer.shutdown(std::net::Shutdown::Both);
                });
            }
            while let Ok(ev) = l.next_event() {
                println!("événement : {ev:?}");
                if let onde_sync::usbmux::DeviceEvent::Attached(id, _) = ev {
                    match onde_sync::usbmux::connect(id, onde_sync::PHONE_USB_PORT) {
                        Ok(_) => println!("  tunnel ouvert vers l'app onde de l'iPhone {id}"),
                        Err(e) => println!("  tunnel vers l'iPhone {id} : {e}"),
                    }
                }
            }
            println!("fin");
        }
        Err(e) => println!("service Apple injoignable : {e}"),
    }
}
