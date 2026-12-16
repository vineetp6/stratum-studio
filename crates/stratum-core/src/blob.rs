//! Content-addressable blob store at `<root>/blobs/sha256/<hash>`.

use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Errors produced by the [`BlobStore`].
#[derive(Debug)]
pub enum BlobError {
    Io(io::Error),
    /// No blob exists for the requested hash.
    Missing(String),
    /// The stored bytes do not hash to the file name.
    HashMismatch { expected: String, actual: String },
    /// The supplied hash is not 64 lowercase hex characters.
    InvalidHash(String),
}

impl fmt::Display for BlobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BlobError::Io(e) => write!(f, "blob store I/O error: {e}"),
            BlobError::Missing(h) => write!(f, "blob {h} is missing"),
            BlobError::HashMismatch { expected, actual } => {
                write!(f, "blob hash mismatch: expected {expected}, got {actual}")
            }
            BlobError::InvalidHash(h) => write!(f, "invalid blob hash: {h}"),
        }
    }
}

impl std::error::Error for BlobError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BlobError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for BlobError {
    fn from(e: io::Error) -> Self {
        BlobError::Io(e)
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Content-addressable store rooted at a document directory.
#[derive(Debug, Clone)]
pub struct BlobStore {
    dir: PathBuf,
}

impl BlobStore {
    /// Opens (creating if needed) `<root>/blobs/sha256/`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, BlobError> {
        let dir = root.as_ref().join("blobs").join("sha256");
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path_for(&self, hash: &str) -> Result<PathBuf, BlobError> {
        let valid = hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            return Err(BlobError::InvalidHash(hash.to_string()));
        }
        Ok(self.dir.join(hash))
    }

    /// Whether a blob with this hash exists.
    pub fn contains(&self, hash: &str) -> bool {
        self.path_for(hash).map(|p| p.is_file()).unwrap_or(false)
    }

    /// Stores `bytes` and returns their SHA-256 hex hash. An existing blob is
    /// reused and no duplicate is written. Writes go to a temp file that is
    /// renamed into place, so readers never see partial content.
    pub fn put(&self, bytes: &[u8]) -> Result<String, BlobError> {
        let hash = sha256_hex(bytes);
        let dest = self.path_for(&hash)?;
        if dest.is_file() {
            return Ok(hash);
        }
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .dir
            .join(format!(".tmp-{}-{}-{}", hash, std::process::id(), n));
        let result = (|| -> io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            io::Write::write_all(&mut f, bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &dest)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            // A concurrent writer may have created the same content.
            if dest.is_file() {
                return Ok(hash);
            }
            return Err(e.into());
        }
        Ok(hash)
    }

    /// Reads a blob and verifies its SHA-256 equals the file name.
    pub fn get(&self, hash: &str) -> Result<Vec<u8>, BlobError> {
        let path = self.path_for(hash)?;
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(BlobError::Missing(hash.to_string()))
            }
            Err(e) => return Err(e.into()),
        };
        let actual = sha256_hex(&bytes);
        if actual != hash {
            return Err(BlobError::HashMismatch {
                expected: hash.to_string(),
                actual,
            });
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("stratum-blob-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn put_get_roundtrip_and_known_hash() {
        let root = temp_root("rt");
        let s = BlobStore::open(&root).unwrap();
        let h = s.put(b"abc").unwrap();
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(root.join("blobs/sha256").join(&h).is_file());
        assert_eq!(s.get(&h).unwrap(), b"abc");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_put_writes_once() {
        let root = temp_root("dup");
        let s = BlobStore::open(&root).unwrap();
        let h1 = s.put(b"same").unwrap();
        let h2 = s.put(b"same").unwrap();
        assert_eq!(h1, h2);
        assert_eq!(fs::read_dir(root.join("blobs/sha256")).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tampered_blob_yields_hash_mismatch() {
        let root = temp_root("bad");
        let s = BlobStore::open(&root).unwrap();
        let h = s.put(b"original").unwrap();
        fs::write(root.join("blobs/sha256").join(&h), b"tampered").unwrap();
        assert!(matches!(s.get(&h), Err(BlobError::HashMismatch { .. })));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_and_invalid_hashes() {
        let root = temp_root("miss");
        let s = BlobStore::open(&root).unwrap();
        assert!(matches!(s.get(&"0".repeat(64)), Err(BlobError::Missing(_))));
        assert!(matches!(s.get("../x"), Err(BlobError::InvalidHash(_))));
        let _ = fs::remove_dir_all(&root);
    }
}
