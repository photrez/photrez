//! # settings - persisted user preferences behind a store trait
//!
//! Owns: reading and writing the flat settings file the shell persists user
//! preferences in (`photrez.locale` today; later keys arrive with the
//! settings surface they belong to).
//!
//! Must not own: locale policy (`i18n/` owns the detection order and the
//! fallback), any UI, or the decision of when a preference is written - the
//! caller that changes a preference performs the write.

use std::path::{Path, PathBuf};

/// The file name inside the per-user config directory.
const FILE_NAME: &str = "settings.json";
const TRUSTED_PATHS_FILE_NAME: &str = "trusted-paths.json";

/// Flat key-value persistence for user preferences.
///
/// Implementations never panic and never block on anything but local file
/// I/O: a read that fails is a missing preference and a write that fails is
/// a lost one; both degrade instead of surfacing an error the user cannot
/// act on.
pub trait SettingsStore: Send + Sync {
    fn read(&self, key: &str) -> Option<String>;
    fn write(&self, key: &str, value: &str);
}

/// A `settings.json`-backed store: one flat JSON object, keys as written.
///
/// The file is read-modify-written on every change so keys written by other
/// parts of the shell survive, and replaced atomically (temp file + rename)
/// so a torn write cannot lose every preference at once.
#[derive(Clone, Debug)]
pub struct FileSettings {
    path: PathBuf,
}

impl FileSettings {
    /// The per-user location: `%APPDATA%\photrez\settings.json` on Windows,
    /// `$XDG_CONFIG_HOME/photrez/settings.json` (or `~/.config/...`)
    /// elsewhere. `None` when the environment names no config directory -
    /// the shell then runs on defaults only.
    pub fn user_default() -> Option<Self> {
        if cfg!(windows) {
            let base = std::env::var_os("APPDATA")?;
            Some(Self::at(Path::new(&base).join("photrez").join(FILE_NAME)))
        } else {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
                })?;
            Some(Self::at(base.join("photrez").join(FILE_NAME)))
        }
    }

    /// A store at an explicit path: tests, and any harness that wants its
    /// own profile.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub(crate) fn trusted_paths_path(&self) -> PathBuf {
        self.path.with_file_name(TRUSTED_PATHS_FILE_NAME)
    }
}

pub(crate) fn user_cache_root() -> Option<PathBuf> {
    cache_root_from(
        cfg!(windows),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn cache_root_from(
    windows: bool,
    local_app_data: Option<PathBuf>,
    xdg_cache_home: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let base = if windows {
        local_app_data
    } else {
        xdg_cache_home
    };
    base.or_else(|| home.map(|path| path.join(".cache")))
        .map(|path| path.join("photrez"))
}

impl SettingsStore for FileSettings {
    fn read(&self, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let root: serde_json::Value = serde_json::from_str(&text).ok()?;
        root.get(key)?.as_str().map(str::to_owned)
    }

    fn write(&self, key: &str, value: &str) {
        if let Err(error) = self.try_write(key, value) {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "photrez: failed to persist setting {key}: {error}"
            );
        }
    }
}

impl FileSettings {
    /// Atomically persist `key = value` via unique `create_new` temp, `sync_all`, rename, and Unix parent sync.
    pub(crate) fn try_write(&self, key: &str, value: &str) -> std::io::Result<()> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        const MAX_TEMP_ATTEMPTS: usize = 16;

        let mut root = self.existing_object();
        root.insert(key.to_owned(), serde_json::Value::String(value.to_owned()));
        let payload = serde_json::to_string_pretty(&root)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let parent = self.path.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "settings path has no parent directory",
            )
        })?;
        std::fs::create_dir_all(parent)?;
        let file_name = self.path.file_name().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "settings path has no file name",
            )
        })?;

        let (temp_path, mut file) = {
            let mut opened = None;
            let mut last_err = None;
            for _ in 0..MAX_TEMP_ATTEMPTS {
                let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
                let temp = parent.join(format!(
                    ".{}.{}.{}.tmp",
                    file_name.to_string_lossy(),
                    std::process::id(),
                    id
                ));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temp)
                {
                    Ok(file) => {
                        opened = Some((temp, file));
                        break;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        last_err = Some(err);
                    }
                    Err(err) => return Err(err),
                }
            }
            match opened {
                Some(pair) => pair,
                None => {
                    return Err(last_err.unwrap_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "could not allocate unique settings temp file",
                        )
                    }));
                }
            }
        };

        let write_result = file
            .write_all(payload.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&temp_path, &self.path) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }
        #[cfg(unix)]
        {
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
    /// The file's current object, or an empty one when it is missing,
    /// unreadable, or not a JSON object.
    fn existing_object(&self) -> serde_json::Map<String, serde_json::Value> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|value| match value {
                serde_json::Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch path unique per test and per process; the file does not
    /// exist yet.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "photrez-settings-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE_NAME)
    }

    #[test]
    fn trusted_paths_file_is_beside_the_injected_settings_file() {
        let settings_path = PathBuf::from("profile").join("settings.json");
        let store = FileSettings::at(&settings_path);
        assert_eq!(
            store.trusted_paths_path(),
            PathBuf::from("profile").join("trusted-paths.json")
        );
    }

    #[test]
    fn cache_root_uses_platform_location_then_home_fallback() {
        assert_eq!(
            cache_root_from(
                true,
                Some(PathBuf::from("local")),
                Some(PathBuf::from("xdg")),
                Some(PathBuf::from("home"))
            ),
            Some(PathBuf::from("local/photrez"))
        );
        assert_eq!(
            cache_root_from(
                false,
                None,
                Some(PathBuf::from("xdg")),
                Some(PathBuf::from("home"))
            ),
            Some(PathBuf::from("xdg/photrez"))
        );
        assert_eq!(
            cache_root_from(false, None, None, Some(PathBuf::from("home"))),
            Some(PathBuf::from("home/.cache/photrez"))
        );
    }

    #[test]
    fn write_then_read_round_trips() {
        let path = scratch("round-trip");
        let store = FileSettings::at(&path);
        store.write("photrez.locale", "id");
        assert_eq!(store.read("photrez.locale").as_deref(), Some("id"));
        // a fresh store at the same path is what a reload sees
        let reloaded = FileSettings::at(&path);
        assert_eq!(reloaded.read("photrez.locale").as_deref(), Some("id"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_and_junk_files_read_as_none() {
        let path = scratch("junk");
        let store = FileSettings::at(&path);
        assert_eq!(store.read("photrez.locale"), None); // no file at all
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(store.read("photrez.locale"), None);
        std::fs::write(&path, "[1,2,3]").unwrap(); // valid JSON, wrong shape
        assert_eq!(store.read("photrez.locale"), None);
        std::fs::write(&path, "{\"photrez.locale\": 7}").unwrap(); // wrong value type
        assert_eq!(store.read("photrez.locale"), None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn write_preserves_other_keys() {
        let path = scratch("preserve");
        let store = FileSettings::at(&path);
        store.write("a", "1");
        store.write("photrez.locale", "id");
        assert_eq!(store.read("a").as_deref(), Some("1"));
        assert_eq!(store.read("photrez.locale").as_deref(), Some("id"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn write_replaces_a_junk_file_with_a_fresh_object() {
        let path = scratch("junk-replaced");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "garbage").unwrap();
        let store = FileSettings::at(&path);
        store.write("photrez.locale", "id");
        assert_eq!(store.read("photrez.locale").as_deref(), Some("id"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn write_leaves_no_fixed_tmp_and_surfaces_rename_failure() {
        let path = scratch("atomic-temp");
        let store = FileSettings::at(&path);
        store
            .try_write("photrez.locale", "en")
            .expect("first write");
        assert_eq!(store.read("photrez.locale").as_deref(), Some("en"));
        assert!(!path.with_file_name("settings.json.tmp").exists());

        // Directory target forces rename failure while verifying temp cleanup.
        let dir_target = scratch("rename-fail");
        std::fs::create_dir_all(&dir_target).expect("directory occupies target");
        let failing = FileSettings::at(&dir_target);
        assert!(failing.try_write("photrez.locale", "id").is_err());
        let parent = dir_target.parent().expect("parent exists");
        let leftovers: Vec<_> = std::fs::read_dir(parent)
            .expect("read parent")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed rename must clean up temp file"
        );

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let _ = std::fs::remove_dir_all(parent);
    }
}
