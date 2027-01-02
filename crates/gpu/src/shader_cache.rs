//! Zero-dependency DXBC disk cache.
//!
//! Compiled shader bytecode is keyed by a 64-bit FNV-1a hash of the exact HLSL
//! source and the profile. A cache hit skips `D3DCompile`, which is the part
//! that costs milliseconds on the first interaction.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// FNV-1a 64-bit hash.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Disk cache format/schema version; bump whenever shader bindings or semantics change.
pub const SHADER_CACHE_VERSION: &str = "v2";

/// A directory of `<hash>_<version>_<profile>.dxbc` files.
#[derive(Clone, Debug)]
pub struct ShaderCache {
    root: PathBuf,
}

impl ShaderCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `PHOTREZ_SHADER_CACHE` when set, then the per-user local data
    /// directory, then the temporary directory.
    pub fn default_root() -> PathBuf {
        if let Some(override_dir) = std::env::var_os("PHOTREZ_SHADER_CACHE") {
            return PathBuf::from(override_dir).join("shader_cache");
        }
        let base = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else if cfg!(target_os = "macos") {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches"))
        } else {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        };
        base.unwrap_or_else(std::env::temp_dir)
            .join("photrez")
            .join("shader_cache")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Cache file for one source text and profile.
    pub fn path(&self, source: &str, profile: &str) -> PathBuf {
        let mut hashed = SHADER_CACHE_VERSION.as_bytes().to_vec();
        hashed.push(0);
        hashed.extend_from_slice(source.as_bytes());
        hashed.push(0);
        hashed.extend_from_slice(profile.as_bytes());
        self.root.join(format!(
            "{:016x}_{SHADER_CACHE_VERSION}_{profile}.dxbc",
            fnv1a64(&hashed)
        ))
    }

    pub fn load(&self, source: &str, profile: &str) -> Option<Vec<u8>> {
        let bytes = fs::read(self.path(source, profile)).ok()?;
        // A DXBC container starts with "DXBC"; anything else is a partial or
        // foreign file and must not be handed to D3D.
        if bytes.len() < 4 || &bytes[..4] != b"DXBC" {
            return None;
        }
        Some(bytes)
    }

    /// Writes through a temporary file so a crash never leaves a half blob.
    pub fn store(&self, source: &str, profile: &str, blob: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let path = self.path(source, profile);
        let temporary = path.with_extension("dxbc.tmp");
        fs::write(&temporary, blob)?;
        fs::rename(&temporary, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "photrez-shader-cache-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn the_hash_is_stable_and_source_sensitive() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(fnv1a64(b"a"), fnv1a64(b"b"));
        assert_eq!(fnv1a64(b"shader"), fnv1a64(b"shader"));
    }

    #[test]
    fn a_stored_blob_round_trips_and_a_foreign_file_is_rejected() {
        let root = scratch("round-trip");
        let _ = fs::remove_dir_all(&root);
        let cache = ShaderCache::new(&root);
        assert_eq!(cache.load("source", "ps_4_1"), None);
        cache.store("source", "ps_4_1", b"DXBCdata").expect("store");
        assert_eq!(cache.load("source", "ps_4_1"), Some(b"DXBCdata".to_vec()));
        assert_eq!(cache.load("source", "ps_5_0"), None);
        let path = cache.path("source", "ps_4_1");
        assert!(path.ends_with(format!(
            "{:016x}_{SHADER_CACHE_VERSION}_ps_4_1.dxbc",
            fnv1a64(b"v2\0source\0ps_4_1")
        )));
        fs::write(&path, b"not bytecode").expect("write");
        assert_eq!(cache.load("source", "ps_4_1"), None);
        let _ = fs::remove_dir_all(&root);
    }
}
