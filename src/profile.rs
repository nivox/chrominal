use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const START_PAGE_LOGO: &[u8] = include_bytes!("../logo.webp");
const START_PAGE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>chrominal</title>
<style>
  * {
    box-sizing: border-box;
  }
  html, body {
    margin: 0;
    width: 100%;
    height: 100%;
    overflow: hidden;
    background: radial-gradient(circle at 50% 42%, #0f1f26 0%, #091016 42%, #060a0e 100%);
    color: #e6edf3;
    font-family: ui-monospace, "JetBrains Mono", "Fira Code", Menlo, Consolas, monospace;
  }
  body {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
  }
  main {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    max-width: 680px;
    width: 100%;
  }
  img {
    width: min(290px, 40vh, 62vw);
    height: auto;
    display: block;
    margin-bottom: 18px;
    filter: drop-shadow(0 18px 40px rgba(0, 0, 0, 0.55));
    user-select: none;
    -webkit-user-drag: none;
  }
  h1 {
    margin: 0 0 10px 0;
    font-size: clamp(28px, 4.2vw, 42px);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.1;
  }
  .prompt {
    color: #38d9e8;
    margin-right: 10px;
  }
  .tagline {
    margin: 0 0 28px 0;
    font-size: clamp(13px, 1.5vw, 15px);
    color: #9aa7b4;
    line-height: 1.45;
  }
  .hints[hidden] {
    display: none;
  }
  .hints {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 10px 16px;
    padding: 12px 18px;
    border-radius: 10px;
    background: rgba(15, 25, 34, 0.68);
    border: 1px solid rgba(56, 217, 232, 0.16);
  }
  .hint {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: #8b98a5;
  }
  kbd {
    display: inline-block;
    padding: 2px 7px;
    font-family: inherit;
    font-size: 12px;
    font-weight: 600;
    color: #dbe7f3;
    background: #14202b;
    border: 1px solid rgba(148, 163, 184, 0.28);
    border-bottom-width: 2px;
    border-radius: 5px;
    line-height: 1.3;
  }
</style>
</head>
<body>
  <main>
    <img src="logo.webp" alt="chrominal">
    <h1><span class="prompt">&gt;_</span>chrominal</h1>
    <p class="tagline">a criminally nerdy way to use Chrome from the terminal</p>
    <div class="hints" id="hints" hidden></div>
  </main>
</body>
</html>
"#;

pub fn start_page_hints_js(hints: &[(String, &str)]) -> String {
    let json = serde_json::to_string(hints).unwrap_or_else(|_| "[]".to_string());
    format!(
        r#"(() => {{
  const el = document.getElementById('hints');
  if (!el) return;
  const items = {json};
  el.textContent = '';
  for (const [key, label] of items) {{
    const span = document.createElement('span');
    span.className = 'hint';
    const kbd = document.createElement('kbd');
    kbd.textContent = key;
    span.appendChild(kbd);
    span.appendChild(document.createTextNode(' ' + label));
    el.appendChild(span);
  }}
  el.hidden = items.length === 0;
}})()"#
    )
}

pub fn start_page_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("start.html")
}

pub fn start_page_logo_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("logo.webp")
}

fn path_to_file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            url.push(b as char);
        } else {
            url.push('%');
            let hex = b"0123456789ABCDEF";
            url.push(hex[(b >> 4) as usize] as char);
            url.push(hex[(b & 0x0f) as usize] as char);
        }
    }
    url
}

pub fn start_page_url(profile_dir: &Path) -> String {
    path_to_file_url(&start_page_path(profile_dir))
}

pub fn is_start_page_url(profile_dir: &Path, url: &str) -> bool {
    url.trim() == start_page_url(profile_dir)
}

fn write_if_changed(path: &Path, content: &[u8]) -> Result<(), String> {
    if fs::read(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("failed to create {}: {e}", path.display()))?;
    f.write_all(content)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    drop(f);
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod {}: {e}", path.display()))?;
    Ok(())
}

pub fn ensure_start_page(profile_dir: &Path) -> Result<String, String> {
    ensure_secure_dir(profile_dir)?;
    write_if_changed(&start_page_logo_path(profile_dir), START_PAGE_LOGO)?;
    write_if_changed(&start_page_path(profile_dir), START_PAGE_HTML.as_bytes())?;
    Ok(start_page_url(profile_dir))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    #[serde(default)]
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
            let mut b: Bookmark = serde_json::from_value(v).ok()?;
            b.url = b.url.trim().to_string();
            if b.url.is_empty() {
                return None;
            }
            let title = b.title.trim();
            b.title = if title.is_empty() {
                b.url.clone()
            } else {
                title.to_string()
            };
            Some(b)
        })
        .collect()
}

pub fn save_bookmarks(profile_dir: &Path, bookmarks: &[Bookmark]) -> Result<(), String> {
    ensure_secure_dir(profile_dir)?;
    let path = bookmarks_path(profile_dir);
    let tmp = profile_dir.join(format!("chrominal_bookmarks.{}.tmp", std::process::id()));
    let encoded = serde_json::to_string_pretty(bookmarks)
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
    if clean_url.is_empty()
        || clean_url == "about:blank"
        || is_start_page_url(profile_dir, clean_url)
    {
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

fn open_lock_file(dir: &Path, name: &str, label: &str) -> Result<(PathBuf, File), String> {
    ensure_secure_dir(dir)?;
    let lock_path = dir.join(name);
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("failed to open {label} {}: {e}", lock_path.display()))?;
    Ok((lock_path, lock_file))
}

pub fn acquire_start_lock(dir: &Path) -> Result<File, String> {
    let (lock_path, lock_file) = open_lock_file(dir, "chrominal.start.lock", "startup lock")?;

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
    let (_lock_path, lock_file) = open_lock_file(dir, "chrominal.lock", "profile lock")?;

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
    let start_url = ensure_start_page(profile_dir)?;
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
    root.insert("homepage".to_string(), json!(start_url));
    root.insert("homepage_is_newtabpage".to_string(), json!(false));

    let session_obj = root
        .entry("session".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = session_obj.as_object_mut() {
        obj.insert("restore_on_startup".to_string(), json!(4));
        obj.insert("startup_urls".to_string(), json!([start_url]));
    }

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

    #[test]
    fn ensure_start_page_writes_assets_and_seeds_prefs() {
        let dir = temp_dir("start-page");
        let url = ensure_start_page(&dir).unwrap();
        assert!(url.starts_with("file://") && url.ends_with("/start.html"));

        let html_path = start_page_path(&dir);
        let logo_path = start_page_logo_path(&dir);
        assert_eq!(
            fs::symlink_metadata(&html_path).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::symlink_metadata(&logo_path).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&logo_path).unwrap(), START_PAGE_LOGO);
        assert!(is_start_page_url(&dir, &url));
        assert!(toggle_bookmark(&dir, "chrominal", &url).is_err());

        fs::create_dir_all(dir.join("Default")).unwrap();
        fs::write(
            dir.join("Default/Preferences"),
            r#"{"session": {"existing": true}}"#,
        )
        .unwrap();
        seed_preferences(&dir).unwrap();
        let prefs: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("Default/Preferences")).unwrap())
                .unwrap();
        assert_eq!(prefs["homepage"], json!(url));
        assert_eq!(prefs["homepage_is_newtabpage"], json!(false));
        assert_eq!(prefs["session"]["existing"], json!(true));
        assert_eq!(prefs["session"]["restore_on_startup"], json!(4));
        assert_eq!(prefs["session"]["startup_urls"], json!([url]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_to_file_url_encodes_special_chars() {
        assert_eq!(
            path_to_file_url(Path::new("/tmp/my profile/100% #1?a/start.html")),
            "file:///tmp/my%20profile/100%25%20%231%3Fa/start.html"
        );
    }
}
