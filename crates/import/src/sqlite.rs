//! Lecteur SQLite **minimal, en lecture seule et en pur Rust** : juste de quoi lire les tables
//! d'une base (comme celle d'eSound) sans dépendre de la bibliothèque C SQLite.
//!
//! Ce qui est géré : en-tête de base, B-arbres de tables (pages intérieures et feuilles),
//! pages de débordement (textes longs), format des enregistrements, colonnes ajoutées par
//! `ALTER TABLE` (valeur absente = NULL), alias `INTEGER PRIMARY KEY` du rowid.
//! Ce qui ne l'est pas (erreur propre, jamais de plantage) : journal WAL non fusionné, tables
//! `WITHOUT ROWID`, encodages UTF-16.
//!
//! Format de référence : <https://www.sqlite.org/fileformat2.html>.
//!
//! Toute lecture est bornée et vérifiée : un fichier corrompu donne une [`SqliteError`].

use std::collections::HashMap;
use std::path::Path;

#[derive(Debug)]
pub enum SqliteError {
    Io(std::io::Error),
    /// Fichier qui n'est pas une base SQLite, ou structure incohérente.
    Corrupt(String),
    /// Fonctionnalité SQLite non prise en charge par ce lecteur.
    Unsupported(String),
    NoSuchTable(String),
}

impl std::fmt::Display for SqliteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SqliteError::Io(e) => write!(f, "lecture impossible : {e}"),
            SqliteError::Corrupt(m) => write!(f, "base SQLite invalide : {m}"),
            SqliteError::Unsupported(m) => write!(f, "base SQLite non prise en charge : {m}"),
            SqliteError::NoSuchTable(t) => write!(f, "table absente : {t}"),
        }
    }
}

impl std::error::Error for SqliteError {}

impl From<std::io::Error> for SqliteError {
    fn from(e: std::io::Error) -> Self {
        SqliteError::Io(e)
    }
}

fn corrupt(m: impl Into<String>) -> SqliteError {
    SqliteError::Corrupt(m.into())
}

/// Une valeur SQLite.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Real(r) => Some(*r as i64),
            _ => None,
        }
    }
}

/// Lignes d'une table, avec le nom des colonnes.
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

impl Table {
    /// Indice d'une colonne par son nom (sans tenir compte de la casse).
    pub fn col(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(name))
    }
}

pub struct Database {
    data: Vec<u8>,
    page_size: usize,
    usable: usize,
    /// Nom de table (en minuscules) → (page racine, SQL de création).
    tables: HashMap<String, (u32, String)>,
}

/// Lit un entier « varint » SQLite (1 à 9 octets). Renvoie (valeur, octets lus).
fn varint(b: &[u8]) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let byte = *b.get(i)?;
        if i == 8 {
            return Some(((v << 8) | u64::from(byte), 9));
        }
        v = (v << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]) as usize)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

/// Profondeur maximale d'un B-arbre (protection contre les boucles d'un fichier corrompu).
const MAX_DEPTH: usize = 64;

impl Database {
    pub fn open(path: &Path) -> Result<Database, SqliteError> {
        Database::from_bytes(std::fs::read(path)?)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Database, SqliteError> {
        if data.len() < 100 || &data[..16] != b"SQLite format 3\0" {
            return Err(corrupt("en-tête absent"));
        }
        let raw = be16(&data, 16).ok_or_else(|| corrupt("taille de page"))?;
        let page_size = if raw == 1 { 65536 } else { raw };
        if !page_size.is_power_of_two() || !(512..=65536).contains(&page_size) {
            return Err(corrupt(format!("taille de page {page_size}")));
        }
        // Octets 18-19 = 2 : base en mode WAL. Elle reste lisible telle quelle ; seules les
        // écritures pas encore fusionnées (fichier `-wal` à côté) sont ignorées.
        let reserved = data[20] as usize;
        let usable = page_size.saturating_sub(reserved);
        if usable < 480 {
            return Err(corrupt("espace utile des pages"));
        }
        let encoding = be32(&data, 56).ok_or_else(|| corrupt("encodage"))?;
        if encoding > 1 {
            return Err(SqliteError::Unsupported("texte en UTF-16".into()));
        }
        let mut db = Database {
            data,
            page_size,
            usable,
            tables: HashMap::new(),
        };
        // Le schéma (`sqlite_master`) est la table de racine 1.
        let mut master = Vec::new();
        db.walk(1, 0, &mut master)?;
        for (_, rec) in master {
            // type, name, tbl_name, rootpage, sql
            if rec.first().and_then(Value::as_str) == Some("table")
                && let (Some(name), Some(root)) = (
                    rec.get(1).and_then(Value::as_str),
                    rec.get(3).and_then(Value::as_i64),
                )
            {
                let sql = rec.get(4).and_then(Value::as_str).unwrap_or("").to_string();
                db.tables
                    .insert(name.to_ascii_lowercase(), (root as u32, sql));
            }
        }
        Ok(db)
    }

    pub fn table_names(&self) -> impl Iterator<Item = &str> {
        self.tables.keys().map(String::as_str)
    }

    fn page(&self, n: u32) -> Result<&[u8], SqliteError> {
        let n = n as usize;
        if n == 0 {
            return Err(corrupt("page 0"));
        }
        let start = (n - 1) * self.page_size;
        self.data
            .get(start..start + self.page_size)
            .ok_or_else(|| corrupt(format!("page {n} hors du fichier")))
    }

    /// Parcourt un B-arbre de table et ajoute ses (rowid, enregistrement) dans l'ordre.
    fn walk(
        &self,
        page_no: u32,
        depth: usize,
        out: &mut Vec<(i64, Vec<Value>)>,
    ) -> Result<(), SqliteError> {
        if depth > MAX_DEPTH {
            return Err(corrupt("B-arbre trop profond (boucle ?)"));
        }
        let page = self.page(page_no)?;
        let hdr = if page_no == 1 { 100 } else { 0 };
        let kind = *page.get(hdr).ok_or_else(|| corrupt("en-tête de page"))?;
        let cells = be16(page, hdr + 3).ok_or_else(|| corrupt("nombre de cellules"))?;
        match kind {
            0x0D => {
                let ptrs = hdr + 8;
                for i in 0..cells {
                    let off = be16(page, ptrs + 2 * i).ok_or_else(|| corrupt("pointeur"))?;
                    out.push(self.leaf_cell(page, off)?);
                }
            }
            0x05 => {
                let ptrs = hdr + 12;
                for i in 0..cells {
                    let off = be16(page, ptrs + 2 * i).ok_or_else(|| corrupt("pointeur"))?;
                    let child = be32(page, off).ok_or_else(|| corrupt("enfant"))?;
                    self.walk(child, depth + 1, out)?;
                }
                let right = be32(page, hdr + 8).ok_or_else(|| corrupt("enfant droit"))?;
                self.walk(right, depth + 1, out)?;
            }
            0x0A | 0x02 => {
                return Err(SqliteError::Unsupported("table WITHOUT ROWID".into()));
            }
            k => return Err(corrupt(format!("type de page {k:#x}"))),
        }
        Ok(())
    }

    /// Cellule d'une feuille de table : taille, rowid, contenu (+ débordement éventuel).
    fn leaf_cell(&self, page: &[u8], off: usize) -> Result<(i64, Vec<Value>), SqliteError> {
        let cell = page
            .get(off..)
            .ok_or_else(|| corrupt("cellule hors page"))?;
        let (size, a) = varint(cell).ok_or_else(|| corrupt("taille de cellule"))?;
        let (rowid, b) = varint(&cell[a..]).ok_or_else(|| corrupt("rowid"))?;
        let size = usize::try_from(size).map_err(|_| corrupt("taille"))?;
        if size > self.data.len() {
            return Err(corrupt("contenu plus grand que le fichier"));
        }
        let body = &cell[a + b..];
        let u = self.usable;
        let x = u - 35;
        let payload = if size <= x {
            body.get(..size)
                .ok_or_else(|| corrupt("contenu tronqué"))?
                .to_vec()
        } else {
            // Contenu trop grand pour la page : début local, suite dans des pages chaînées.
            let m = ((u - 12) * 32 / 255) - 23;
            let k = m + ((size - m) % (u - 4));
            let local = if k <= x { k } else { m };
            let mut payload = Vec::with_capacity(size);
            payload.extend_from_slice(body.get(..local).ok_or_else(|| corrupt("local"))?);
            let mut next = be32(body, local).ok_or_else(|| corrupt("débordement"))?;
            let mut guard = 0usize;
            while payload.len() < size {
                guard += 1;
                if next == 0 || guard > self.data.len() / self.page_size + 1 {
                    return Err(corrupt("chaîne de débordement"));
                }
                let p = self.page(next)?;
                next = be32(p, 0).ok_or_else(|| corrupt("débordement"))?;
                let take = (size - payload.len()).min(u - 4);
                payload.extend_from_slice(p.get(4..4 + take).ok_or_else(|| corrupt("page"))?);
            }
            payload
        };
        Ok((rowid as i64, record(&payload)?))
    }

    /// Lit toute une table.
    pub fn read_table(&self, name: &str) -> Result<Table, SqliteError> {
        let (root, sql) = self
            .tables
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| SqliteError::NoSuchTable(name.into()))?;
        let defs = parse_columns(sql);
        let columns: Vec<String> = defs.iter().map(|d| d.name.clone()).collect();
        let rowid_alias = defs.iter().position(|d| d.rowid_alias);
        let mut raw = Vec::new();
        self.walk(*root, 0, &mut raw)?;
        let rows = raw
            .into_iter()
            .map(|(rowid, mut rec)| {
                rec.resize(columns.len().max(rec.len()), Value::Null);
                if let Some(i) = rowid_alias
                    && rec[i] == Value::Null
                {
                    rec[i] = Value::Int(rowid);
                }
                // Affinité REAL : SQLite range 1.0 comme l'entier 1 et le reconvertit à la
                // lecture ; on fait de même.
                for (v, d) in rec.iter_mut().zip(&defs) {
                    if d.real
                        && let Value::Int(i) = *v
                    {
                        *v = Value::Real(i as f64);
                    }
                }
                rec
            })
            .collect();
        Ok(Table { columns, rows })
    }
}

/// Décode un enregistrement : en-tête (types des colonnes) puis valeurs.
fn record(p: &[u8]) -> Result<Vec<Value>, SqliteError> {
    let (hlen, mut pos) = varint(p).ok_or_else(|| corrupt("en-tête d'enregistrement"))?;
    let hlen = usize::try_from(hlen).map_err(|_| corrupt("en-tête"))?;
    if hlen > p.len() {
        return Err(corrupt("en-tête d'enregistrement tronqué"));
    }
    let mut types = Vec::new();
    while pos < hlen {
        let (t, n) = varint(&p[pos..hlen]).ok_or_else(|| corrupt("type de colonne"))?;
        types.push(t);
        pos += n;
    }
    let mut body = hlen;
    let mut out = Vec::with_capacity(types.len());
    for t in types {
        let int = |len: usize, body: usize| -> Result<i64, SqliteError> {
            let bytes = p.get(body..body + len).ok_or_else(|| corrupt("entier"))?;
            // Entier signé big-endian sur `len` octets.
            let mut v: i64 = if bytes.first().is_some_and(|b| b & 0x80 != 0) {
                -1
            } else {
                0
            };
            for &b in bytes {
                v = (v << 8) | i64::from(b);
            }
            Ok(v)
        };
        let (v, len) = match t {
            0 => (Value::Null, 0),
            1 => (Value::Int(int(1, body)?), 1),
            2 => (Value::Int(int(2, body)?), 2),
            3 => (Value::Int(int(3, body)?), 3),
            4 => (Value::Int(int(4, body)?), 4),
            5 => (Value::Int(int(6, body)?), 6),
            6 => (Value::Int(int(8, body)?), 8),
            7 => {
                let bytes = p.get(body..body + 8).ok_or_else(|| corrupt("réel"))?;
                let mut a = [0u8; 8];
                a.copy_from_slice(bytes);
                (Value::Real(f64::from_be_bytes(a)), 8)
            }
            8 => (Value::Int(0), 0),
            9 => (Value::Int(1), 0),
            10 | 11 => return Err(corrupt("type de colonne réservé")),
            n => {
                let len = usize::try_from((n - 12) / 2).map_err(|_| corrupt("longueur"))?;
                let bytes = p
                    .get(body..body + len)
                    .ok_or_else(|| corrupt("valeur tronquée"))?;
                if n % 2 == 0 {
                    (Value::Blob(bytes.to_vec()), len)
                } else {
                    (
                        Value::Text(String::from_utf8_lossy(bytes).into_owned()),
                        len,
                    )
                }
            }
        };
        out.push(v);
        body += len;
    }
    Ok(out)
}

/// Une colonne déclarée dans un `CREATE TABLE`.
#[derive(Debug, PartialEq)]
struct ColumnDef {
    name: String,
    /// `INTEGER PRIMARY KEY` : la valeur est le rowid.
    rowid_alias: bool,
    /// Affinité REAL (type contenant REAL, FLOA ou DOUB).
    real: bool,
}

/// Colonnes d'un `CREATE TABLE`. Analyse simple, qui suffit aux schémas usuels : découpe aux
/// virgules de premier niveau.
fn parse_columns(sql: &str) -> Vec<ColumnDef> {
    let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) else {
        return Vec::new();
    };
    if close <= open {
        return Vec::new();
    }
    let inner = &sql[open + 1..close];
    let mut parts = Vec::new();
    let (mut depth, mut start, mut quote) = (0i32, 0usize, None::<char>);
    for (i, c) in inner.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '[') => quote = Some(']'),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    parts
        .into_iter()
        .filter_map(|def| {
            let def = def.trim();
            let upper = def.to_ascii_uppercase();
            if ["PRIMARY", "UNIQUE", "CHECK", "FOREIGN", "CONSTRAINT"]
                .iter()
                .any(|k| upper.starts_with(k))
            {
                return None;
            }
            let name = if let Some(rest) = def.strip_prefix('"') {
                rest.split('"').next().unwrap_or("")
            } else if let Some(rest) = def.strip_prefix('`') {
                rest.split('`').next().unwrap_or("")
            } else if let Some(rest) = def.strip_prefix('[') {
                rest.split(']').next().unwrap_or("")
            } else {
                def.split_whitespace().next().unwrap_or("")
            };
            let squashed: String = upper.split_whitespace().collect::<Vec<_>>().join(" ");
            // Type déclaré = ce qui suit le nom (sans les guillemets du nom).
            let decl = squashed.get(name.len().min(squashed.len())..).unwrap_or("");
            let int_affinity = decl.contains("INT");
            let real = !int_affinity && ["REAL", "FLOA", "DOUB"].iter().any(|k| decl.contains(k));
            Some(ColumnDef {
                name: name.to_string(),
                rowid_alias: squashed.contains("INTEGER PRIMARY KEY"),
                real,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints() {
        assert_eq!(varint(&[0x05]), Some((5, 1)));
        assert_eq!(varint(&[0x81, 0x00]), Some((128, 2)));
        assert_eq!(varint(&[0xff; 9]), Some((u64::MAX, 9)));
        assert_eq!(varint(&[0x81]), None);
    }

    #[test]
    fn columns_of_create_table() {
        let cols = parse_columns(
            r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY, name TEXT NOT NULL, [x y] REAL, v DECIMAL(10, 2), PRIMARY KEY (id))"#,
        );
        let summary: Vec<(&str, bool, bool)> = cols
            .iter()
            .map(|c| (c.name.as_str(), c.rowid_alias, c.real))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("id", true, false),
                ("name", false, false),
                ("x y", false, true),
                ("v", false, false),
            ]
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(Database::from_bytes(vec![0u8; 4096]).is_err());
        assert!(Database::from_bytes(b"SQLite format 3\0".to_vec()).is_err());
    }
}
