//! Format des échanges : une ligne d'en-tête ASCII `VERBE longueur\n`, puis `longueur` octets.
//! Réponses : `OK longueur\n` + données, ou `ERR longueur\n` + message.
//!
//! Tout est borné : en-tête de 256 octets au plus, charge utile en mémoire de 64 Mo au plus
//! (les fichiers audio, eux, sont copiés par morceaux sans tout charger).

use std::io::{self, BufRead, Read, Write};

pub const MAX_HEADER: usize = 256;
pub const MAX_PAYLOAD: u64 = 64 * 1024 * 1024;

fn invalid(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.to_string())
}

/// Lit une ligne d'en-tête : (verbe, longueur).
pub fn read_header(r: &mut impl BufRead) -> io::Result<(String, u64)> {
    let mut line = Vec::with_capacity(32);
    let n = r.take(MAX_HEADER as u64).read_until(b'\n', &mut line)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connexion fermée",
        ));
    }
    if line.last() != Some(&b'\n') {
        return Err(invalid("en-tête trop long"));
    }
    let text = std::str::from_utf8(&line[..line.len() - 1]).map_err(|_| invalid("en-tête"))?;
    let (verb, len) = text.split_once(' ').ok_or_else(|| invalid("en-tête"))?;
    let len: u64 = len.trim().parse().map_err(|_| invalid("longueur"))?;
    if verb.is_empty() || !verb.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(invalid("verbe"));
    }
    Ok((verb.to_string(), len))
}

/// Lit une charge utile entière (bornée).
pub fn read_payload(r: &mut impl Read, len: u64) -> io::Result<Vec<u8>> {
    if len > MAX_PAYLOAD {
        return Err(invalid("données trop grandes"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

pub fn write_msg(w: &mut impl Write, verb: &str, payload: &[u8]) -> io::Result<()> {
    w.write_all(format!("{verb} {}\n", payload.len()).as_bytes())?;
    w.write_all(payload)?;
    w.flush()
}

/// Échappe un champ texte pour un fichier à tabulations (`\t`, `\n`, `\r`, `\\`).
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\t' => o.push_str("\\t"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            c => o.push(c),
        }
    }
    o
}

pub fn unescape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => o.push('\t'),
                Some('n') => o.push('\n'),
                Some('r') => o.push('\r'),
                Some(other) => o.push(other),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_are_bounded() {
        let mut buf = Vec::new();
        write_msg(&mut buf, "HELLO", "é\nx".as_bytes()).unwrap();
        let mut r = std::io::Cursor::new(buf);
        let (v, n) = read_header(&mut r).unwrap();
        assert_eq!((v.as_str(), n), ("HELLO", 4));
        assert_eq!(read_payload(&mut r, n).unwrap(), "é\nx".as_bytes());
        // En-tête sans fin de ligne, verbe invalide, longueur absurde.
        assert!(read_header(&mut std::io::Cursor::new(vec![b'A'; 1000])).is_err());
        assert!(read_header(&mut std::io::Cursor::new(b"hello 3\n".to_vec())).is_err());
        assert!(read_payload(&mut std::io::Cursor::new(Vec::new()), u64::MAX).is_err());
    }

    #[test]
    fn escaping() {
        let s = "a\tb\\c\nd";
        assert_eq!(unescape(&escape(s)), s);
        assert!(!escape(s).contains('\t'));
    }
}
