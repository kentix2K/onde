//! Comparaison des deux options de persistance (PROMPT.md §4) sur la même bibliothèque :
//! - snapshot `rkyv` (un fichier, rechargé d'un bloc, tris compris) ;
//! - base `redb` (une ligne par morceau, rechargée puis index reconstruit).
//!
//! Usage : cargo run --release -p onde-library --example store_compare -- [nombre de morceaux]
#![allow(clippy::unwrap_used)]

use std::time::Instant;

use onde_library::index::{TrackInput, TrackMeta, synthetic};
use onde_library::{Library, LibraryBuilder, store};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};

const TRACKS: TableDefinition<u32, &[u8]> = TableDefinition::new("tracks");

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn get_str<'a>(b: &'a [u8], pos: &mut usize) -> &'a str {
    let n = u32::from_le_bytes(b[*pos..*pos + 4].try_into().unwrap()) as usize;
    *pos += 4;
    let s = std::str::from_utf8(&b[*pos..*pos + n]).unwrap();
    *pos += n;
    s
}

fn encode(lib: &Library, id: u32) -> Vec<u8> {
    let t = lib.track(id).unwrap();
    let m = lib.meta_ref(id).unwrap();
    let mut v = Vec::with_capacity(160);
    for s in [
        lib.folder_path(t.folder),
        lib.str(t.file_name),
        m.title,
        m.artist,
        m.album_artist,
        m.album,
        m.genre,
    ] {
        put_str(&mut v, s);
    }
    for n in [
        u64::from(m.track_no),
        u64::from(m.disc_no),
        u64::from(m.year),
        u64::from(m.duration_ms),
        t.size,
        t.mtime_ns as u64,
        u64::from(t.added_at),
    ] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    v
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000);
    let dir = std::env::temp_dir().join("onde-store-compare");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = synthetic(n);
    println!("bibliothèque synthétique : {} morceaux", lib.track_count());

    // --- rkyv
    let snap = dir.join("library.bin");
    let t = Instant::now();
    let size = store::save(&lib, &snap).unwrap();
    let w = t.elapsed();
    let mut loads = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        let l = store::load(&snap).unwrap();
        loads.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(l.track_count(), n);
    }
    loads.sort_by(f64::total_cmp);
    println!(
        "rkyv  : écriture {:.0} ms, fichier {:.1} Mo, chargement complet (tris compris) p50 {:.1} ms",
        w.as_secs_f64() * 1000.0,
        size as f64 / 1e6,
        loads[2]
    );

    // --- redb
    let dbp = dir.join("library.redb");
    let t = Instant::now();
    {
        let db = Database::create(&dbp).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx.open_table(TRACKS).unwrap();
            for id in 0..lib.track_count() as u32 {
                table.insert(id, encode(&lib, id).as_slice()).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let w = t.elapsed();
    let size = std::fs::metadata(&dbp).unwrap().len();
    let mut loads = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        let db = Database::open(&dbp).unwrap();
        let tx = db.begin_read().unwrap();
        let table = tx.open_table(TRACKS).unwrap();
        let mut b = LibraryBuilder::with_capacity(n);
        for row in table.iter().unwrap() {
            let (_, v) = row.unwrap();
            let v = v.value();
            let mut p = 0;
            let strs: Vec<&str> = (0..7).map(|_| get_str(v, &mut p)).collect();
            let nums: Vec<u64> = (0..7)
                .map(|k| u64::from_le_bytes(v[p + 8 * k..p + 8 * k + 8].try_into().unwrap()))
                .collect();
            let meta = TrackMeta {
                title: strs[2].into(),
                artist: strs[3].into(),
                album_artist: strs[4].into(),
                album: strs[5].into(),
                genre: strs[6].into(),
                track_no: nums[0] as u16,
                disc_no: nums[1] as u16,
                year: nums[2] as u16,
                duration_ms: nums[3] as u32,
                ..Default::default()
            };
            b.add_track(&TrackInput {
                folder: strs[0],
                file_name: strs[1],
                size: nums[4],
                mtime_ns: nums[5] as i64,
                added_at: nums[6] as u32,
                meta: meta.as_ref(),
                cover: None,
            });
        }
        let l = b.finish();
        loads.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(l.track_count(), n);
    }
    loads.sort_by(f64::total_cmp);
    println!(
        "redb  : écriture {:.0} ms, fichier {:.1} Mo, chargement + reconstruction de l'index p50 {:.1} ms",
        w.as_secs_f64() * 1000.0,
        size as f64 / 1e6,
        loads[2]
    );
    let _ = std::fs::remove_dir_all(&dir);
}
