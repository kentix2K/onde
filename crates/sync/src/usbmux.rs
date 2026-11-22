//! Client « usbmux » : le service d'Apple installé avec iTunes (« Apple Mobile Device
//! Service ») qui gère les iPhone branchés et ouvre des connexions TCP vers une app de
//! l'iPhone **à travers le câble USB**. C'est ce qu'utilisent iTunes, Sideloadly, Xcode...
//!
//! Protocole (le même que `libusbmuxd`) : sur `127.0.0.1:27015` (Windows), des messages avec
//! un en-tête de 16 octets (longueur totale, version = 1, type = 8 « plist », étiquette), en
//! petit-boutiste, suivis d'un dictionnaire au format plist XML.
//! - `Listen` : le service envoie ensuite un message `Attached` / `Detached` à chaque iPhone
//!   branché ou débranché (lecture bloquante : rien ne tourne entre deux événements).
//! - `Connect` (DeviceID, port) : réponse `Result` 0, puis la connexion devient un tunnel TCP
//!   vers ce port de l'iPhone.
//!
//! Linux (usbmuxd sur une socket Unix) n'est pas encore pris en charge.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const SERVICE: ([u8; 4], u16) = ([127, 0, 0, 1], 27015);
const VERSION_PLIST: u32 = 1;
const MESSAGE_PLIST: u32 = 8;
const MAX_MESSAGE: u32 = 1 << 20;

// ------------------------------------------------------------------ plist XML minimal

/// Valeur d'un plist (le sous-ensemble utilisé par usbmux).
#[derive(Debug, Clone, PartialEq)]
pub enum Plist {
    Dict(Vec<(String, Plist)>),
    Array(Vec<Plist>),
    String(String),
    Integer(i64),
    Bool(bool),
    Other,
}

impl Plist {
    pub fn get(&self, key: &str) -> Option<&Plist> {
        match self {
            Plist::Dict(d) => d.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Plist::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Plist::Integer(i) => Some(*i),
            _ => None,
        }
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Écrit un dictionnaire plist XML (clés → texte ou entier).
fn write_dict(entries: &[(&str, Plist)]) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    for (k, v) in entries {
        s.push_str(&format!("\t<key>{}</key>\n", escape_xml(k)));
        match v {
            Plist::String(t) => s.push_str(&format!("\t<string>{}</string>\n", escape_xml(t))),
            Plist::Integer(i) => s.push_str(&format!("\t<integer>{i}</integer>\n")),
            Plist::Bool(true) => s.push_str("\t<true/>\n"),
            Plist::Bool(false) => s.push_str("\t<false/>\n"),
            _ => {}
        }
    }
    s.push_str("</dict>\n</plist>\n");
    s
}

/// Analyseur XML tolérant, limité aux éléments de plist (profondeur bornée).
struct Parser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    /// Prochaine balise : (nom, fermante ?, auto-fermante ?). Saute `<?...?>`, `<!...>`.
    fn next_tag(&mut self) -> Option<(&'a str, bool, bool)> {
        loop {
            let start = self.pos + self.s.get(self.pos..)?.find('<')?;
            let end = start + self.s.get(start..)?.find('>')?;
            self.pos = end + 1;
            let inner = self.s.get(start + 1..end)?;
            if inner.starts_with('?') || inner.starts_with('!') {
                continue;
            }
            let closing = inner.starts_with('/');
            let self_closing = inner.ends_with('/');
            let name = inner
                .trim_start_matches('/')
                .trim_end_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            return Some((name, closing, self_closing));
        }
    }

    /// Texte jusqu'à la balise fermante `</name>`.
    fn text_until(&mut self, name: &str) -> Option<String> {
        let close = format!("</{name}>");
        let rel = self.s.get(self.pos..)?.find(&close)?;
        let text = self.s.get(self.pos..self.pos + rel)?;
        self.pos += rel + close.len();
        Some(unescape_xml(text))
    }

    fn value(&mut self, tag: (&'a str, bool, bool), depth: usize) -> Option<Plist> {
        if depth > 16 {
            return None;
        }
        let (name, closing, self_closing) = tag;
        if closing {
            return None;
        }
        Some(match name {
            "dict" if self_closing => Plist::Dict(Vec::new()),
            "dict" => {
                let mut d = Vec::new();
                loop {
                    let t = self.next_tag()?;
                    if t.0 == "dict" && t.1 {
                        break;
                    }
                    if t.0 != "key" {
                        return None;
                    }
                    let key = if t.2 {
                        String::new()
                    } else {
                        self.text_until("key")?
                    };
                    let vt = self.next_tag()?;
                    d.push((key, self.value(vt, depth + 1)?));
                }
                Plist::Dict(d)
            }
            "array" if self_closing => Plist::Array(Vec::new()),
            "array" => {
                let mut a = Vec::new();
                loop {
                    let t = self.next_tag()?;
                    if t.0 == "array" && t.1 {
                        break;
                    }
                    a.push(self.value(t, depth + 1)?);
                }
                Plist::Array(a)
            }
            "string" if self_closing => Plist::String(String::new()),
            "string" => Plist::String(self.text_until("string")?),
            "integer" => Plist::Integer(self.text_until("integer")?.trim().parse().ok()?),
            "true" => Plist::Bool(true),
            "false" => Plist::Bool(false),
            other if self_closing => {
                let _ = other;
                Plist::Other
            }
            other => {
                self.text_until(other)?;
                Plist::Other
            }
        })
    }
}

/// Lit le dictionnaire racine d'un plist XML.
pub fn parse_plist(xml: &str) -> Option<Plist> {
    let mut p = Parser { s: xml, pos: 0 };
    loop {
        let t = p.next_tag()?;
        if t.0 == "plist" && !t.1 {
            let v = p.next_tag()?;
            return p.value(v, 0);
        }
    }
}

// ------------------------------------------------------------------ messages

fn send(stream: &mut TcpStream, tag: u32, entries: &[(&str, Plist)]) -> io::Result<()> {
    let body = write_dict(entries);
    let len = 16 + body.len() as u32;
    let mut msg = Vec::with_capacity(len as usize);
    for v in [len, VERSION_PLIST, MESSAGE_PLIST, tag] {
        msg.extend_from_slice(&v.to_le_bytes());
    }
    msg.extend_from_slice(body.as_bytes());
    stream.write_all(&msg)?;
    stream.flush()
}

fn recv(stream: &mut TcpStream) -> io::Result<Plist> {
    let mut h = [0u8; 16];
    stream.read_exact(&mut h)?;
    let len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    if !(16..=MAX_MESSAGE).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message usbmux invalide",
        ));
    }
    let mut body = vec![0u8; (len - 16) as usize];
    stream.read_exact(&mut body)?;
    parse_plist(&String::from_utf8_lossy(&body))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "plist usbmux illisible"))
}

fn base(message: &str) -> Vec<(&'static str, Plist)> {
    vec![
        ("MessageType", Plist::String(message.into())),
        ("ClientVersionString", Plist::String("onde".into())),
        ("ProgName", Plist::String("onde".into())),
        ("BundleID", Plist::String("dev.onde.player".into())),
        ("kLibUSBMuxVersion", Plist::Integer(3)),
    ]
}

fn open_service() -> io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(&SocketAddr::from(SERVICE), Duration::from_secs(2))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

fn check_result(reply: &Plist) -> io::Result<()> {
    match reply.get("Number").and_then(Plist::as_int) {
        Some(0) => Ok(()),
        Some(3) => Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "l'app onde n'est pas ouverte sur l'iPhone",
        )),
        Some(n) => Err(io::Error::other(format!("usbmux : erreur {n}"))),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "réponse usbmux inattendue",
        )),
    }
}

/// Événement du service : un iPhone branché ou débranché.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// (identifiant de session, connexion « USB » ou « Network »).
    Attached(u32, String),
    Detached(u32),
}

/// Abonnement aux branchements : `next_event()` bloque jusqu'au prochain événement.
pub struct Listener {
    stream: TcpStream,
}

impl Listener {
    /// `Err` si le service d'Apple n'est pas installé ou pas démarré.
    pub fn start() -> io::Result<Listener> {
        let mut stream = open_service()?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        send(&mut stream, 1, &base("Listen"))?;
        check_result(&recv(&mut stream)?)?;
        stream.set_read_timeout(None)?;
        Ok(Listener { stream })
    }

    pub fn next_event(&mut self) -> io::Result<DeviceEvent> {
        loop {
            let m = recv(&mut self.stream)?;
            let id = m.get("DeviceID").and_then(Plist::as_int).unwrap_or(-1);
            let Ok(id) = u32::try_from(id) else { continue };
            match m.get("MessageType").and_then(Plist::as_str) {
                Some("Attached") => {
                    let kind = m
                        .get("Properties")
                        .and_then(|p| p.get("ConnectionType"))
                        .and_then(Plist::as_str)
                        .unwrap_or("USB")
                        .to_string();
                    return Ok(DeviceEvent::Attached(id, kind));
                }
                Some("Detached") => return Ok(DeviceEvent::Detached(id)),
                _ => {} // « Paired » et autres : ignorés
            }
        }
    }

    /// Débloque `next_event()` depuis un autre thread (fermeture de l'appli).
    pub fn closer(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }
}

/// Ouvre un tunnel TCP vers `port` sur l'iPhone `device`.
pub fn connect(device: u32, port: u16) -> io::Result<TcpStream> {
    let mut stream = open_service()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut msg = base("Connect");
    msg.push(("DeviceID", Plist::Integer(i64::from(device))));
    // Le port est attendu en ordre réseau (octets inversés), comme `htons`.
    msg.push(("PortNumber", Plist::Integer(i64::from(port.swap_bytes()))));
    send(&mut stream, 2, &msg)?;
    check_result(&recv(&mut stream)?)?;
    stream.set_read_timeout(None)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_round_trip_and_real_messages() {
        let xml = write_dict(&[
            ("MessageType", Plist::String("Connect".into())),
            ("PortNumber", Plist::Integer(5305)),
            ("Name", Plist::String("a < b & c".into())),
        ]);
        let p = parse_plist(&xml).unwrap();
        assert_eq!(
            p.get("MessageType").and_then(Plist::as_str),
            Some("Connect")
        );
        assert_eq!(p.get("PortNumber").and_then(Plist::as_int), Some(5305));
        assert_eq!(p.get("Name").and_then(Plist::as_str), Some("a < b & c"));

        // Message « Attached » tel qu'envoyé par le service (format de libusbmuxd).
        let attached = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>DeviceID</key>
	<integer>7</integer>
	<key>MessageType</key>
	<string>Attached</string>
	<key>Properties</key>
	<dict>
		<key>ConnectionSpeed</key>
		<integer>480000000</integer>
		<key>ConnectionType</key>
		<string>USB</string>
		<key>DeviceID</key>
		<integer>7</integer>
		<key>LocationID</key>
		<integer>0</integer>
		<key>ProductID</key>
		<integer>4776</integer>
		<key>SerialNumber</key>
		<string>00008130-000000000000001E</string>
		<key>UDID</key>
		<data>AAAA</data>
		<key>Empty</key>
		<array/>
		<key>Flag</key>
		<true/>
	</dict>
</dict>
</plist>"#;
        let p = parse_plist(attached).unwrap();
        assert_eq!(p.get("DeviceID").and_then(Plist::as_int), Some(7));
        assert_eq!(
            p.get("Properties")
                .and_then(|x| x.get("ConnectionType"))
                .and_then(Plist::as_str),
            Some("USB")
        );
        assert!(parse_plist("<plist><dict><key>x</key>").is_none());
        assert!(parse_plist("n'importe quoi").is_none());
        assert_eq!(47_381u16.swap_bytes(), 0x15B9);
    }
}
