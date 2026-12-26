use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserializer, Visitor};
use serde::Deserialize;

use crate::cli::{ClickBehavior, DarkMode, RenderScale, ScreencastFormat, DEFAULT_HINT_SCALE};

pub const DEFAULT_SEARCH_ENGINE: &str = "https://duckduckgo.com/?q={}";
pub const DEFAULT_HINT_ALPHABET: &str = "sadfjklewcmpgh";
pub const DEFAULT_ZOOM_LEVELS: &[u16] = &[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum LayoutScale {
    #[default]
    Auto,
    Fixed(f64),
}

impl LayoutScale {
    pub fn as_option(self) -> Option<f64> {
        match self {
            LayoutScale::Auto => None,
            LayoutScale::Fixed(v) => Some(v),
        }
    }
}

impl<'de> Deserialize<'de> for LayoutScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ScaleVisitor;

        impl<'de> Visitor<'de> for ScaleVisitor {
            type Value = LayoutScale;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("\"auto\" or a positive finite number")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.eq_ignore_ascii_case("auto") {
                    Ok(LayoutScale::Auto)
                } else {
                    Err(E::custom(format!(
                        "invalid scale value (expected \"auto\" or positive number): {v}"
                    )))
                }
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                self.visit_f64(v as f64)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                self.visit_f64(v as f64)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if !v.is_finite() || v <= 0.0 {
                    return Err(E::custom(format!(
                        "scale must be a positive finite number: {v}"
                    )));
                }
                Ok(LayoutScale::Fixed(v))
            }
        }

        deserializer.deserialize_any(ScaleVisitor)
    }
}

fn deserialize_opt_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let opt = Option::<String>::deserialize(deserializer)?;
    Ok(opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }))
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub browser: BrowserConfig,
    pub display: DisplayConfig,
    pub navigation: NavigationConfig,
    pub hints: HintsConfig,
    pub reader: ReaderConfig,
    pub keys: KeysConfig,
    pub debug: DebugConfig,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserConfig {
    #[serde(deserialize_with = "deserialize_opt_string")]
    pub chrome: Option<String>,
    pub chrome_args: Vec<String>,
    #[serde(deserialize_with = "deserialize_opt_string")]
    pub profile_dir: Option<String>,
    #[serde(deserialize_with = "deserialize_opt_string")]
    pub homepage: Option<String>,
    pub search_engine: String,
    pub autoplay: bool,
    pub clear_history_on_exit: bool,
    #[serde(deserialize_with = "deserialize_opt_string")]
    pub editor: Option<String>,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            chrome: None,
            chrome_args: Vec::new(),
            profile_dir: None,
            homepage: None,
            search_engine: DEFAULT_SEARCH_ENGINE.to_string(),
            autoplay: true,
            clear_history_on_exit: true,
            editor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplayConfig {
    pub scale: LayoutScale,
    pub render_scale: RenderScale,
    pub format: ScreencastFormat,
    pub quality: u8,
    pub max_fps: u8,
    pub whole_frame: bool,
    pub top_bar: bool,
    pub perf_bar: bool,
    pub default_zoom: u16,
    pub zoom_levels: Vec<u16>,
    pub dark_mode: DarkMode,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            scale: LayoutScale::Auto,
            render_scale: RenderScale::Auto,
            format: ScreencastFormat::Auto,
            quality: 85,
            max_fps: 30,
            whole_frame: false,
            top_bar: true,
            perf_bar: false,
            default_zoom: 100,
            zoom_levels: DEFAULT_ZOOM_LEVELS.to_vec(),
            dark_mode: DarkMode::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavigationConfig {
    pub scroll_step: i32,
    pub after_click: ClickBehavior,
    pub pointer_coarse_cells: i32,
    pub pointer_fine_px: i32,
}

impl Default for NavigationConfig {
    fn default() -> Self {
        Self {
            scroll_step: 80,
            after_click: ClickBehavior::Normal,
            pointer_coarse_cells: 5,
            pointer_fine_px: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HintsConfig {
    pub scale: f64,
    pub alphabet: String,
}

impl Default for HintsConfig {
    fn default() -> Self {
        Self {
            scale: DEFAULT_HINT_SCALE,
            alphabet: DEFAULT_HINT_ALPHABET.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReaderConfig {
    pub max_width: u16,
    pub html_max_width_ch: u16,
    pub html_font_size_px: u16,
}

impl Default for ReaderConfig {
    fn default() -> Self {
        Self {
            max_width: 88,
            html_max_width_ch: 72,
            html_font_size_px: 18,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyBindingValue {
    Command(String),
    Unbind,
}

impl<'de> Deserialize<'de> for KeyBindingValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BindingVisitor;

        impl<'de> Visitor<'de> for BindingVisitor {
            type Value = KeyBindingValue;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a command string or false to unbind")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    Ok(KeyBindingValue::Unbind)
                } else {
                    Ok(KeyBindingValue::Command(trimmed.to_string()))
                }
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                if !v {
                    Ok(KeyBindingValue::Unbind)
                } else {
                    Err(E::custom("expected command string or false to unbind"))
                }
            }
        }

        deserializer.deserialize_any(BindingVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeysConfig {
    pub inherit_defaults: bool,
    pub normal: BTreeMap<String, KeyBindingValue>,
    pub normal_selection: BTreeMap<String, KeyBindingValue>,
    pub reader_html: BTreeMap<String, KeyBindingValue>,
    pub reader_text: BTreeMap<String, KeyBindingValue>,
    pub pointer: BTreeMap<String, KeyBindingValue>,
    pub caret: BTreeMap<String, KeyBindingValue>,
    pub reader_caret: BTreeMap<String, KeyBindingValue>,
    pub insert: BTreeMap<String, KeyBindingValue>,
    pub browser: BTreeMap<String, KeyBindingValue>,
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            inherit_defaults: true,
            normal: BTreeMap::new(),
            normal_selection: BTreeMap::new(),
            reader_html: BTreeMap::new(),
            reader_text: BTreeMap::new(),
            pointer: BTreeMap::new(),
            caret: BTreeMap::new(),
            reader_caret: BTreeMap::new(),
            insert: BTreeMap::new(),
            browser: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DebugConfig {
    #[serde(deserialize_with = "deserialize_opt_string")]
    pub trace: Option<String>,
}

impl Config {
    pub fn from_toml(raw: &str) -> Result<Self, String> {
        let cfg: Config = toml::from_str(raw).map_err(|e| e.to_string())?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_browser()?;
        self.validate_display()?;
        self.validate_navigation()?;
        self.validate_hints()?;
        self.validate_reader()?;
        crate::input::keymap::Keymap::from_config(&self.keys).map(|_| ())
    }

    fn validate_browser(&self) -> Result<(), String> {
        if self.browser.search_engine.trim().is_empty()
            || !self.browser.search_engine.contains("{}")
        {
            return Err("browser.search_engine must be non-empty and contain '{}'".to_string());
        }
        Ok(())
    }

    fn validate_display(&self) -> Result<(), String> {
        if let LayoutScale::Fixed(v) = self.display.scale {
            if !v.is_finite() || v <= 0.0 {
                return Err(format!(
                    "display.scale must be 'auto' or a positive finite number: {v}"
                ));
            }
        }
        if let RenderScale::Fixed(v) = self.display.render_scale {
            if !v.is_finite() || !(0.25..=4.0).contains(&v) {
                return Err(format!(
                    "display.render_scale must be 'auto' or between 0.25 and 4.0: {v}"
                ));
            }
        }
        check_range("display.quality", self.display.quality, 1, 100)?;
        check_range("display.max_fps", self.display.max_fps, 1, 60)?;
        check_range("display.default_zoom", self.display.default_zoom, 25, 400)?;
        validate_zoom_levels(&self.display.zoom_levels)
    }

    fn validate_navigation(&self) -> Result<(), String> {
        check_range(
            "navigation.scroll_step",
            self.navigation.scroll_step,
            1,
            2000,
        )?;
        check_range(
            "navigation.pointer_coarse_cells",
            self.navigation.pointer_coarse_cells,
            1,
            100,
        )?;
        check_range(
            "navigation.pointer_fine_px",
            self.navigation.pointer_fine_px,
            1,
            200,
        )
    }

    fn validate_hints(&self) -> Result<(), String> {
        if !self.hints.scale.is_finite() || !(0.5..=4.0).contains(&self.hints.scale) {
            return Err(format!(
                "hints.scale must be between 0.5 and 4.0: {}",
                self.hints.scale
            ));
        }
        let chars: Vec<char> = self.hints.alphabet.chars().collect();
        if chars.len() < 2 {
            return Err("hints.alphabet must contain at least 2 characters".to_string());
        }
        let mut seen = HashSet::with_capacity(chars.len());
        for ch in chars {
            if !ch.is_ascii_lowercase() {
                return Err(format!(
                    "hints.alphabet must contain only ASCII lowercase letters (a-z): {ch:?}"
                ));
            }
            if !seen.insert(ch) {
                return Err(format!(
                    "hints.alphabet must not contain duplicate characters: {ch:?}"
                ));
            }
        }
        Ok(())
    }

    fn validate_reader(&self) -> Result<(), String> {
        check_range("reader.max_width", self.reader.max_width, 20, 300)?;
        check_range(
            "reader.html_max_width_ch",
            self.reader.html_max_width_ch,
            20,
            200,
        )?;
        check_range(
            "reader.html_font_size_px",
            self.reader.html_font_size_px,
            8,
            48,
        )
    }

    pub fn hints_alphabet_chars(&self) -> Vec<char> {
        self.hints.alphabet.chars().collect()
    }
}

fn check_range<T: PartialOrd + std::fmt::Display>(
    name: &str,
    val: T,
    min: T,
    max: T,
) -> Result<(), String> {
    if val < min || val > max {
        return Err(format!("{name} must be between {min} and {max}: {val}"));
    }
    Ok(())
}

fn validate_zoom_levels(levels: &[u16]) -> Result<(), String> {
    if levels.is_empty() {
        return Err("display.zoom_levels must not be empty".to_string());
    }
    for pair in levels.windows(2) {
        if pair[0] >= pair[1] {
            return Err("display.zoom_levels must be strictly ascending".to_string());
        }
    }
    for &z in levels {
        check_range("display.zoom_levels entries", z, 25, 400)?;
    }
    Ok(())
}

pub fn default_config_path_with<F>(env_lookup: &F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(xdg) = env_lookup("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(xdg).join("chrominal").join("config.toml"));
    }
    let home = env_lookup("HOME").filter(|s| !s.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("chrominal")
            .join("config.toml"),
    )
}

pub fn load_from_path(path: &Path) -> Result<Config, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read config {}: {e}", path.display()))?;
    Config::from_toml(&raw).map_err(|e| format!("invalid config {}: {e}", path.display()))
}

pub fn expand_tilde(raw: &str, home: Option<&str>) -> PathBuf {
    if raw == "~" {
        if let Some(h) = home.filter(|s| !s.is_empty()) {
            return PathBuf::from(h);
        }
    } else if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(h) = home.filter(|s| !s.is_empty()) {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn default_config_toml_matches_config_default() {
        let raw = include_str!("../docs/default_config.toml");
        let parsed = Config::from_toml(raw).expect("docs/default_config.toml must be valid");
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn partial_toml_preserves_defaults() {
        let raw = r#"
[display]
max_fps = 15
scale = 1.5

[navigation]
after_click = "stay"
"#;
        let cfg = Config::from_toml(raw).unwrap();
        assert_eq!(cfg.display.max_fps, 15);
        assert_eq!(cfg.display.scale, LayoutScale::Fixed(1.5));
        assert_eq!(cfg.display.quality, 85);
        assert_eq!(cfg.navigation.after_click, ClickBehavior::Stay);
        assert_eq!(cfg.navigation.scroll_step, 80);
        assert_eq!(cfg.browser.search_engine, DEFAULT_SEARCH_ENGINE);
        let dark_prefer = Config::from_toml("[display]\ndark_mode = \"prefer\"\n").unwrap();
        assert_eq!(dark_prefer.display.dark_mode, DarkMode::Prefer);
        let dark_force = Config::from_toml("[display]\ndark_mode = \"force\"\n").unwrap();
        assert_eq!(dark_force.display.dark_mode, DarkMode::Force);
    }

    #[test]
    fn rejects_unknown_fields_and_invalid_values() {
        assert!(Config::from_toml("[unknown]\nfoo = 1\n").is_err());
        assert!(Config::from_toml("[browser]\nsearch_engine = \"https://example.com\"\n").is_err());
        assert!(Config::from_toml("[display]\nquality = 0\n").is_err());
        assert!(Config::from_toml("[display]\nquality = 101\n").is_err());
        assert!(Config::from_toml("[display]\nmax_fps = 61\n").is_err());
        assert!(Config::from_toml("[display]\ndefault_zoom = 10\n").is_err());
        assert!(Config::from_toml("[display]\nzoom_levels = []\n").is_err());
        assert!(Config::from_toml("[display]\nzoom_levels = [100, 90]\n").is_err());
        assert!(Config::from_toml("[display]\ndark_mode = \"invalid\"\n").is_err());
        assert!(Config::from_toml("[navigation]\nscroll_step = 0\n").is_err());
        assert!(Config::from_toml("[hints]\nscale = 0.2\n").is_err());
        assert!(Config::from_toml("[hints]\nalphabet = \"a\"\n").is_err());
        assert!(Config::from_toml("[hints]\nalphabet = \"aba\"\n").is_err());
        assert!(Config::from_toml("[hints]\nalphabet = \"abC\"\n").is_err());
        assert!(Config::from_toml("[reader]\nmax_width = 10\n").is_err());
        assert!(Config::from_toml("[reader]\nhtml_max_width_ch = 5\n").is_err());
        assert!(Config::from_toml("[reader]\nhtml_font_size_px = 60\n").is_err());
        assert!(Config::from_toml("[keys.unknown]\n\"j\" = \"scroll down\"\n").is_err());
        assert!(Config::from_toml("[keys.insert]\n\"gg\" = \"exit\"\n").is_err());
        assert!(Config::from_toml("[keys.browser]\n\"Ctrl-a\" = \"scroll down\"\n").is_err());
        assert!(Config::from_toml("[keys.normal]\n\"Ctrl-\" = \"quit\"\n").is_err());
        assert!(Config::from_toml("[keys.normal]\n\"j\" = \"scroll sideways\"\n").is_err());
    }

    #[test]
    fn parses_keys_overrides_and_unbinds() {
        let raw = r#"
[keys]
inherit_defaults = true

[keys.normal]
"u" = false
"J" = "scroll-half down"

[keys.pointer]
"z" = "snap"

[keys.reader_text]
"q" = ""
"#;
        let cfg = Config::from_toml(raw).unwrap();
        assert_eq!(cfg.keys.normal.get("u"), Some(&KeyBindingValue::Unbind));
        assert_eq!(
            cfg.keys.pointer.get("z"),
            Some(&KeyBindingValue::Command("snap".into()))
        );
        assert_eq!(
            cfg.keys.reader_text.get("q"),
            Some(&KeyBindingValue::Unbind)
        );
    }

    #[test]
    fn resolves_xdg_config_path_and_expands_tilde() {
        let mut map = HashMap::new();
        map.insert("HOME".to_string(), "/home/tester".to_string());
        let lookup = |k: &str| map.get(k).cloned();
        assert_eq!(
            default_config_path_with(&lookup),
            Some(PathBuf::from("/home/tester/.config/chrominal/config.toml"))
        );

        map.insert("XDG_CONFIG_HOME".to_string(), "/xdg".to_string());
        let lookup = |k: &str| map.get(k).cloned();
        assert_eq!(
            default_config_path_with(&lookup),
            Some(PathBuf::from("/xdg/chrominal/config.toml"))
        );

        assert_eq!(
            expand_tilde("~/.local/share/chrominal", Some("/home/tester")),
            PathBuf::from("/home/tester/.local/share/chrominal")
        );
        assert_eq!(
            expand_tilde("/opt/chrominal", Some("/home/tester")),
            PathBuf::from("/opt/chrominal")
        );
    }
}
