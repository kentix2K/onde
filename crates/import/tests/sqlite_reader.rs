//! Le mini-lecteur SQLite face à une base produite par le vrai SQLite (`tests/fixtures/
//! sample.db`, générée par Python `sqlite3`) : B-arbre sur plusieurs niveaux (pages de 512
//! octets), textes longs en pages de débordement, entiers de toutes tailles, réels, NULL,
//! blobs, Unicode, colonne ajoutée par `ALTER TABLE`, alias `INTEGER PRIMARY KEY`.
//!
//! Règle de génération (script : `tools/make-sqlite-fixture.py`) : pour i de 1
//! à 600, `name` = « nom i é✓ » ou, si i est multiple de 50, « long » répété 300 + i fois ;
//! `big` = NULL si i multiple de 7, sinon i × 1 000 003 × (−1 si i impair) × (10⁹ si i
//! multiple de 3) ; `ratio` = i / 3 ; `data` = (i mod 256) répété (i mod 5) fois ;
//! `extra` = « x » pour i = 600 seulement.

use onde_import::sqlite::{Database, Value};

#[test]
fn reads_every_row_exactly() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.db");
    let db = Database::open(&path).unwrap();
    let t = db.read_table("items").unwrap();
    assert_eq!(t.columns, ["id", "name", "big", "ratio", "data", "extra"]);
    assert_eq!(t.rows.len(), 600);
    for (k, row) in t.rows.iter().enumerate() {
        let i = k as i64 + 1;
        assert_eq!(row[0], Value::Int(i), "id {i}");
        let name = if i % 50 == 0 {
            "long ".repeat(300 + i as usize)
        } else {
            format!("nom {i} é✓")
        };
        assert_eq!(row[1], Value::Text(name), "name {i}");
        let big = if i % 7 == 0 {
            Value::Null
        } else {
            let sign = if i % 2 == 1 { -1 } else { 1 };
            let scale = if i % 3 == 0 { 1_000_000_000 } else { 1 };
            Value::Int(i * 1_000_003 * sign * scale)
        };
        assert_eq!(row[2], big, "big {i}");
        assert_eq!(row[3], Value::Real(i as f64 / 3.0), "ratio {i}");
        let blob = vec![(i % 256) as u8; (i % 5) as usize];
        assert_eq!(row[4], Value::Blob(blob), "data {i}");
        let extra = if i == 600 {
            Value::Text("x".into())
        } else {
            Value::Null
        };
        assert_eq!(row[5], extra, "extra {i}");
    }
    let other = db.read_table("OTHER").unwrap();
    assert_eq!(
        other.rows,
        vec![vec![Value::Text("a".into()), Value::Int(1)]]
    );
    assert!(db.read_table("absente").is_err());
}

#[test]
fn truncated_file_is_an_error_not_a_crash() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.db");
    let bytes = std::fs::read(path).unwrap();
    for cut in [100, 512, 1024, 4096, bytes.len() / 2] {
        let r = Database::from_bytes(bytes[..cut].to_vec())
            .and_then(|db| db.read_table("items").map(|_| ()));
        assert!(r.is_err(), "coupe à {cut}");
    }
    // Octets aléatoires dans les pages : jamais de panique.
    let mut seed = 0x1234_5678_u64;
    for _ in 0..200 {
        let mut b = bytes.clone();
        for _ in 0..20 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let at = 100 + (seed as usize) % (b.len() - 100);
            b[at] = (seed >> 32) as u8;
        }
        if let Ok(db) = Database::from_bytes(b) {
            let _ = db.read_table("items");
        }
    }
}
