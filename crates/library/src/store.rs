//! Persistance : un **snapshot binaire** de l'index (sérialisé avec `rkyv`).
//!
//! Format : en-tête de 16 octets (`ONDELIB\0` + version + réservé) puis les données rkyv,
//! alignées sur 16 octets. L'écriture passe par un fichier temporaire renommé ensuite :
//! une coupure de courant ne laisse jamais un index à moitié écrit.
//! Le snapshot est un **cache** : s'il est absent, corrompu ou d'une ancienne version, on le
//! reconstruit par un scan (les fichiers audio, eux, ne sont jamais touchés).

use std::io::Write;
use std::path::Path;

use rkyv::rancor::Error as RkyvError;
use rkyv::util::AlignedVec;

use crate::LibraryError;
use crate::index::Library;

const MAGIC: &[u8; 8] = b"ONDELIB\0";
/// À incrémenter à chaque changement de structure de l'index.
pub const FORMAT_VERSION: u32 = 1;
const HEADER: usize = 16;

pub fn save(lib: &Library, path: &Path) -> Result<u64, LibraryError> {
    let bytes = rkyv::to_bytes::<RkyvError>(lib).map_err(|e| LibraryError::Store(e.to_string()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(LibraryError::Io)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(LibraryError::Io)?;
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        f.write_all(&header).map_err(LibraryError::Io)?;
        f.write_all(&bytes).map_err(LibraryError::Io)?;
        f.sync_all().map_err(LibraryError::Io)?;
    }
    std::fs::rename(&tmp, path).map_err(LibraryError::Io)?;
    Ok((HEADER + bytes.len()) as u64)
}

pub fn load(path: &Path) -> Result<Library, LibraryError> {
    let mut file = std::fs::File::open(path).map_err(LibraryError::Io)?;
    let len = file.metadata().map_err(LibraryError::Io)?.len() as usize;
    // Lecture directe dans un tampon aligné : les données rkyv commencent à l'octet 16.
    let mut buf: AlignedVec<16> = AlignedVec::with_capacity(len);
    buf.extend_from_reader(&mut file)
        .map_err(LibraryError::Io)?;
    if buf.len() < HEADER || &buf[..8] != MAGIC {
        return Err(LibraryError::Store("fichier d'index non reconnu".into()));
    }
    let version = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    if version != FORMAT_VERSION {
        return Err(LibraryError::Store(format!(
            "version d'index {version}, attendue {FORMAT_VERSION}"
        )));
    }
    // `from_bytes` valide toute la structure avant de la reconstruire : un fichier abîmé
    // donne une erreur, jamais un comportement indéfini.
    rkyv::from_bytes::<Library, RkyvError>(&buf[HEADER..])
        .map_err(|e| LibraryError::Store(e.to_string()))
}
