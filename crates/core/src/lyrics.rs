//! Paroles synchronisées au format LRC : une ligne de texte par instant, `[mm:ss.cc] texte`.
//!
//! Les lignes sont triées par temps, donc trouver la ligne chantée à un instant donné est une
//! recherche dichotomique (quelques comparaisons, aucune allocation).

/// Taille maximale acceptée pour un fichier de paroles (protège la mémoire).
pub const MAX_BYTES: usize = 300_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lyrics {
    /// (instant en millisecondes, texte), triées par instant. Un texte vide = passage sans
    /// paroles.
    lines: Vec<(u32, String)>,
}

impl Lyrics {
    /// Lecture tolérante : les lignes sans horodatage (titre, auteur, lignes abîmées) sont
    /// ignorées. `None` s'il ne reste aucune ligne horodatée.
    pub fn parse(text: &str) -> Option<Lyrics> {
        if text.len() > MAX_BYTES {
            return None;
        }
        let mut offset_ms: i64 = 0;
        let mut lines: Vec<(u32, String)> = Vec::new();
        for raw in text.lines() {
            let mut rest = raw.trim();
            // Une ligne peut porter plusieurs horodatages : `[00:12.00][01:15.00] refrain`.
            let mut stamps: Vec<u32> = Vec::new();
            while let Some(inner) = rest.strip_prefix('[') {
                let Some(end) = inner.find(']') else { break };
                let tag = &inner[..end];
                if let Some(ms) = parse_stamp(tag) {
                    stamps.push(ms);
                } else if let Some(v) = tag.strip_prefix("offset:") {
                    offset_ms = v.trim().parse().unwrap_or(0);
                } else {
                    break; // `[ar:...]`, `[ti:...]` : pas des paroles
                }
                rest = inner[end + 1..].trim_start();
            }
            for ms in stamps {
                lines.push((ms, rest.trim().to_string()));
            }
        }
        if lines.is_empty() {
            return None;
        }
        // `offset` positif = paroles affichées plus tôt (convention LRC).
        if offset_ms != 0 {
            for l in &mut lines {
                l.0 = (i64::from(l.0) - offset_ms).clamp(0, i64::from(u32::MAX)) as u32;
            }
        }
        lines.sort_by_key(|l| l.0);
        Some(Lyrics { lines })
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Texte de la ligne `i` (vide hors limites).
    pub fn text(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", |l| l.1.as_str())
    }

    /// Instant de début de la ligne `i`, en millisecondes.
    pub fn start_ms(&self, i: usize) -> Option<u32> {
        self.lines.get(i).map(|l| l.0)
    }

    /// Ligne en cours à l'instant `ms` : la dernière commencée. `None` avant la première.
    pub fn line_at(&self, ms: u32) -> Option<usize> {
        self.lines.partition_point(|l| l.0 <= ms).checked_sub(1)
    }

    /// Instant du prochain changement de ligne après `ms` (`None` après la dernière).
    pub fn next_change_ms(&self, ms: u32) -> Option<u32> {
        self.lines
            .get(self.lines.partition_point(|l| l.0 <= ms))
            .map(|l| l.0)
    }
}

/// `mm:ss`, `mm:ss.c`, `mm:ss.cc` ou `mm:ss.mmm` (le séparateur des fractions peut être `:`).
fn parse_stamp(tag: &str) -> Option<u32> {
    let (min, rest) = tag.split_once(':')?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    let digits = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit())
    };
    if !digits(min, 3) || !digits(sec, 2) || !(frac.is_empty() || digits(frac, 3)) {
        return None;
    }
    let min: u32 = min.parse().ok()?;
    let sec: u32 = sec.parse().ok()?;
    if sec >= 60 {
        return None;
    }
    let frac_ms = match frac.len() {
        0 => 0,
        1 => frac.parse::<u32>().ok()? * 100,
        2 => frac.parse::<u32>().ok()? * 10,
        _ => frac.parse::<u32>().ok()?,
    };
    Some(min * 60_000 + sec * 1000 + frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_finds_lines() {
        let text = "[ti:Essai]\n[ar:Quelqu'un]\n[00:05.50] un\n\n[00:10.123]deux\n[01:00] \n\
                    [00:20.5][00:02.00] refrain\nligne sans temps\n[xx:yy] abîmée\n";
        let l = Lyrics::parse(text).unwrap_or_default();
        assert_eq!(l.len(), 5);
        assert_eq!(l.start_ms(0), Some(2000));
        assert_eq!(l.text(0), "refrain");
        assert_eq!(l.text(1), "un");
        assert_eq!(l.start_ms(2), Some(10_123));
        assert_eq!(l.start_ms(3), Some(20_500));
        assert_eq!(l.text(4), "");
        assert_eq!(l.line_at(0), None);
        assert_eq!(l.line_at(2000), Some(0));
        assert_eq!(l.line_at(9999), Some(1));
        assert_eq!(l.line_at(999_999), Some(4));
        assert_eq!(l.next_change_ms(0), Some(2000));
        assert_eq!(l.next_change_ms(2000), Some(5500));
        assert_eq!(l.next_change_ms(60_000), None);
        assert_eq!(l.text(99), "");
    }

    #[test]
    fn offset_and_rejects() {
        let l = Lyrics::parse("[offset:500]\n[00:01.00]a\n[00:00.20]b\n").unwrap_or_default();
        assert_eq!(l.start_ms(0), Some(0));
        assert_eq!(l.text(0), "b");
        assert_eq!(l.start_ms(1), Some(500));
        assert_eq!(Lyrics::parse("paroles sans temps\n[ar:x]\n"), None);
        assert_eq!(Lyrics::parse(""), None);
        assert_eq!(Lyrics::parse("[00:99.00] secondes impossibles"), None);
        assert_eq!(Lyrics::parse(&"[00:01.00] x\n".repeat(40_000)), None);
    }
}
