use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

pub fn bookmarks_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("chrominal_bookmarks.json")
}

pub fn load_bookmarks(profile_dir: &Path) -> Vec<Bookmark> {
    let path = bookmarks_path(profile_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let url = v.get("url")?.as_str()?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            let title = v
                .get("title")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&url)
                .to_string();
            Some(Bookmark { title, url })
        })
        .collect()
}

pub fn save_bookmarks(profile_dir: &Path, bookmarks: &[Bookmark]) -> Result<(), String> {
    ensure_secure_dir(profile_dir)?;
    let path = bookmarks_path(profile_dir);
    let tmp = profile_dir.join(format!("chrominal_bookmarks.{}.tmp", std::process::id()));
    let arr: Vec<Value> = bookmarks
        .iter()
        .map(|b| json!({ "title": b.title, "url": b.url }))
        .collect();
    let encoded = serde_json::to_string_pretty(&Value::Array(arr))
        .map_err(|e| format!("failed to encode bookmarks: {e}"))?;
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("failed to create {}: {e}", tmp.display()))?;
    f.write_all(encoded.as_bytes())
        .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    drop(f);
    fs::rename(&tmp, &path).map_err(|e| format!("failed to save {}: {e}", path.display()))?;
    Ok(())
}

/// Toggles a bookmark by URL and eagerly persists to disk.
/// Returns `Ok(true)` if added, `Ok(false)` if removed.
pub fn toggle_bookmark(profile_dir: &Path, title: &str, url: &str) -> Result<bool, String> {
    let clean_url = url.trim();
    if clean_url.is_empty() || clean_url == "about:blank" {
        return Err("cannot bookmark empty page".to_string());
    }
    let clean_title = title.trim();
    let display_title = if clean_title.is_empty() {
        clean_url
    } else {
        clean_title
    };
    let mut bookmarks = load_bookmarks(profile_dir);
    if let Some(pos) = bookmarks.iter().position(|b| b.url == clean_url) {
        bookmarks.remove(pos);
        save_bookmarks(profile_dir, &bookmarks)?;
        Ok(false)
    } else {
        bookmarks.insert(
            0,
            Bookmark {
                title: display_title.to_string(),
                url: clean_url.to_string(),
            },
        );
        save_bookmarks(profile_dir, &bookmarks)?;
        Ok(true)
    }
}

pub fn remove_bookmark(profile_dir: &Path, url: &str) -> Result<(), String> {
    let mut bookmarks = load_bookmarks(profile_dir);
    let before = bookmarks.len();
    bookmarks.retain(|b| b.url != url);
    if bookmarks.len() != before {
        save_bookmarks(profile_dir, &bookmarks)?;
    }
    Ok(())
}

/// Removes Chrome's SQLite History files so browsing history is not retained on disk.
pub fn cleanup_chrome_history(profile_dir: &Path) {
    let default_dir = profile_dir.join("Default");
    for name in ["History", "History-journal", "History-wal", "History-shm"] {
        let _ = fs::remove_file(default_dir.join(name));
    }
}

pub struct ProfileGuard {
    #[allow(dead_code)]
    pub path: PathBuf,
    _lock_file: File,
}

pub fn default_profile_dir() -> Result<PathBuf, String> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("chrominal").join("profile"));
        }
    }
    let home = env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("chrominal")
        .join("profile"))
}

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join("chrominal.sock")
}

pub fn acquire_start_lock(dir: &Path) -> Result<File, String> {
    ensure_secure_dir(dir)?;
    let lock_path = dir.join("chrominal.start.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("failed to open startup lock {}: {e}", lock_path.display()))?;

    let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(format!(
            "failed to acquire startup lock {}",
            lock_path.display()
        ));
    }
    Ok(lock_file)
}

pub fn prepare_profile(dir: &Path) -> Result<ProfileGuard, String> {
    ensure_secure_dir(dir)?;
    let lock_path = dir.join("chrominal.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("failed to open profile lock {}: {e}", lock_path.display()))?;

    let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(format!(
            "profile {} is already in use by another chrominal instance",
            dir.display()
        ));
    }

    seed_preferences(dir)?;

    Ok(ProfileGuard {
        path: dir.to_path_buf(),
        _lock_file: lock_file,
    })
}

pub fn ensure_secure_dir(dir: &Path) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }

    if !dir.exists() {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("failed to create profile dir {}: {e}", dir.display()))?;
    }

    let meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("failed to stat profile dir {}: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "profile path {} must be a real directory (not a symlink)",
            dir.display()
        ));
    }

    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(format!(
            "profile dir {} is owned by uid {}, expected {}",
            dir.display(),
            meta.uid(),
            euid
        ));
    }

    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("failed to chmod 0700 {}: {e}", dir.display()))?;
    }

    Ok(())
}

pub fn seed_preferences(profile_dir: &Path) -> Result<(), String> {
    let default_dir = profile_dir.join("Default");
    if !default_dir.exists() {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&default_dir)
            .map_err(|e| format!("failed to create {}: {e}", default_dir.display()))?;
    }
    let prefs_path = default_dir.join("Preferences");
    let mut root: Map<String, Value> = if prefs_path.exists() {
        let raw = fs::read_to_string(&prefs_path)
            .map_err(|e| format!("failed to read {}: {e}", prefs_path.display()))?;
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    } else {
        Map::new()
    };

    root.insert("credentials_enable_service".to_string(), json!(false));

    let profile_obj = root
        .entry("profile".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = profile_obj.as_object_mut() {
        obj.insert("password_manager_enabled".to_string(), json!(false));
    }

    let autofill_obj = root
        .entry("autofill".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = autofill_obj.as_object_mut() {
        obj.insert("profile_enabled".to_string(), json!(false));
        obj.insert("credit_card_enabled".to_string(), json!(false));
    }

    let encoded = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|e| format!("failed to serialize Preferences: {e}"))?;
    fs::write(&prefs_path, encoded)
        .map_err(|e| format!("failed to write {}: {e}", prefs_path.display()))?;
    fs::set_permissions(&prefs_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod {}: {e}", prefs_path.display()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!("chrominal-profile-test-{name}-{nanos}"))
    }

    #[test]
    fn creates_0700_dir_seeds_preferences_and_locks() {
        let dir = temp_dir("basic");
        let guard = prepare_profile(&dir).unwrap();

        let meta = fs::symlink_metadata(&dir).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o700);

        let prefs_raw = fs::read_to_string(dir.join("Default/Preferences")).unwrap();
        let prefs: Value = serde_json::from_str(&prefs_raw).unwrap();
        assert_eq!(prefs["credentials_enable_service"], json!(false));
        assert_eq!(prefs["profile"]["password_manager_enabled"], json!(false));
        assert_eq!(prefs["autofill"]["profile_enabled"], json!(false));
        assert_eq!(prefs["autofill"]["credit_card_enabled"], json!(false));

        // Second concurrent lock must fail.
        assert!(prepare_profile(&dir).is_err());

        drop(guard);
        // After dropping guard, lock can be acquired again.
        let _guard2 = prepare_profile(&dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_existing_preferences_keys() {
        let dir = temp_dir("preserve");
        fs::create_dir_all(dir.join("Default")).unwrap();
        fs::write(
            dir.join("Default/Preferences"),
            r#"{"custom_key": 42, "profile": {"name": "test"}}"#,
        )
        .unwrap();

        seed_preferences(&dir).unwrap();
        let prefs: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("Default/Preferences")).unwrap())
                .unwrap();
        assert_eq!(prefs["custom_key"], json!(42));
        assert_eq!(prefs["profile"]["name"], json!("test"));
        assert_eq!(prefs["profile"]["password_manager_enabled"], json!(false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmarks_persist_eagerly_and_cleanup_removes_chrome_history() {
        let dir = temp_dir("bookmarks");
        ensure_secure_dir(&dir).unwrap();
        assert!(load_bookmarks(&dir).is_empty());

        assert!(toggle_bookmark(&dir, "Rust", "https://rust-lang.org").unwrap());
        assert!(toggle_bookmark(&dir, "HN", "https://news.ycombinator.com").unwrap());
        let loaded = load_bookmarks(&dir);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].url, "https://news.ycombinator.com");
        assert_eq!(loaded[1].url, "https://rust-lang.org");

        // Toggling an existing URL removes it.
        assert!(!toggle_bookmark(&dir, "Rust", "https://rust-lang.org").unwrap());
        assert_eq!(load_bookmarks(&dir).len(), 1);

        // Removing Chrome History files works cleanly.
        let def = dir.join("Default");
        fs::create_dir_all(&def).unwrap();
        fs::write(def.join("History"), b"sqlite").unwrap();
        fs::write(def.join("History-wal"), b"wal").unwrap();
        cleanup_chrome_history(&dir);
        assert!(!def.join("History").exists());
        assert!(!def.join("History-wal").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
