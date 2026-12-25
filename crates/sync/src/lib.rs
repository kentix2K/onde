//! `onde-sync` : synchronisation de la bibliothèque du PC vers le téléphone, **sur le réseau
//! local uniquement** (aucun serveur sur Internet).
//!
//! - Le PC fait tourner un petit serveur TCP ([`server`]) : un thread bloqué sur `accept`
//!   (0 % de CPU tant que personne ne se connecte).
//! - Le téléphone ([`client`]) trouve le PC sur son sous-réseau, s'appaire une fois avec un
//!   code à 6 chiffres affiché par le PC, puis à chaque ouverture : récupère la liste des
//!   morceaux ([`manifest`]), télécharge ce qui manque (avec reprise), supprime ce que le PC
//!   n'a plus, et échange favoris et écoutes ([`userdata`]).
//! - Protocole ([`wire`]) : une ligne d'en-tête `VERBE longueur` puis la charge utile.
//! - **Par câble USB** ([`usbmux`]) : le PC ouvre la connexion vers l'app de l'iPhone par le
//!   service d'Apple ; ensuite, même protocole (le téléphone pose les questions, le PC répond).
//! - **Récupération** ([`recover`]) : sur demande du PC, l'iPhone branché par câble lui envoie
//!   sa musique (sens inverse, l'iPhone ne fait que lire).
//! - **Garde-fous** : le PC n'envoie pas de liste vide ; le téléphone refuse une synchro qui
//!   lui retirerait d'un coup l'essentiel de sa musique (voir [`client::SyncError::WouldErase`]).
//!
//! Sécurité : un jeton secret de 256 bits (tiré par le générateur du système) est remis au
//! téléphone à l'appairage ; sans lui, le serveur ne donne rien d'autre que son nom. Les
//! données ne sont **pas chiffrées** (réseau domestique ; voir CLAUDE.md).

pub mod client;
pub mod manifest;
pub mod recover;
pub mod server;
pub mod usbmux;
pub mod userdata;
pub mod wire;

/// Port TCP par défaut du serveur du PC.
pub const DEFAULT_PORT: u16 = 47_380;
/// Port sur lequel l'app iPhone attend le PC à travers le câble USB (boucle locale seulement).
pub const PHONE_USB_PORT: u16 = 47_381;
/// Version du protocole (incrémentée à chaque changement incompatible).
pub const PROTOCOL: &str = "onde-sync 1";

/// Clé stable d'un fichier du PC : FNV-1a 64 bits de son chemin, en hexadécimal.
pub fn key_for_path(path: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in path.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Une clé valide : 16 chiffres hexadécimaux (protège les noms de fichiers construits avec).
pub fn is_key(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Jeton aléatoire (hexadécimal) de `bytes` octets, tiré par le système.
pub fn random_hex(bytes: usize) -> Option<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).ok()?;
    Some(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Code d'appairage à 6 chiffres.
pub fn pairing_code() -> Option<String> {
    let n = getrandom::u32().ok()?;
    Some(format!("{:06}", n % 1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_tokens() {
        let k = key_for_path("C:\\Musique\\a.flac");
        assert!(is_key(&k));
        assert_eq!(k, key_for_path("C:\\Musique\\a.flac"));
        assert_ne!(k, key_for_path("C:\\Musique\\b.flac"));
        assert!(!is_key("../../etc/passwd"));
        let t = random_hex(32).unwrap_or_default();
        assert_eq!(t.len(), 64);
        assert_ne!(t, random_hex(32).unwrap_or_default());
        assert_eq!(pairing_code().unwrap_or_default().len(), 6);
    }
}
