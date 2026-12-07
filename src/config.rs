use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: Window,
    pub editor: Editor,
    pub ui: Ui,
    pub theme: Theme,
    pub performance: Performance,
    pub keys: BTreeMap<String, String>,
    pub plugins: BTreeMap<String, Plugin>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Window {
    pub width: i32,
    pub height: i32,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Editor {
    pub font_family: String,
    pub font_size: u32,
    pub wrap: bool,
    pub tab_width: u32,
    pub margin: i32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Ui {
    pub header: bool,
    pub statusbar: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Theme {
    pub background: String,
    pub text: String,
    pub caret: String,
    pub selection: String,
    pub selection_text: String,
    pub bar: String,
    pub status: String,
    pub accent: String,
    pub custom_css: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Performance {
    pub undo_levels: u32,
    pub max_open_kib: usize,
    pub software_renderer: bool,
    // Renderer preference. "auto" preserves the old software_renderer behavior.
    pub renderer: String,
    // QUICKNOTES_GDK_V4: optional GTK graphics features disabled at startup.
    pub gdk_disable: String,
    // glibc-only: release unneeded heap pages shortly after GTK startup.
    pub trim_idle_heap: bool,
    // Default keeps desktop single-instance integration; false can save
    // memory on some systems but gives each invocation its own editor.
    pub single_instance: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Plugin {
    pub enabled: bool,
    pub code: String,
    pub order: i32,
    pub settings: BTreeMap<String, toml::Value>,
}

impl Default for Window {
    fn default() -> Self {
        Self { width: 1060, height: 730, title: "QuickNotes".into() }
    }
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            font_family: "monospace".into(), font_size: 12,
            wrap: false, tab_width: 4, margin: 16,
        }
    }
}
impl Default for Ui {
    fn default() -> Self { Self { header: true, statusbar: true } }
}
impl Theme {
    // Only migrate the EXACT palette shipped with v0.2.0. User-defined dark
    // themes (or even one customized color) remain untouched.
    fn legacy_default() -> Self {
        Self {
            background: "#151a22".into(), text: "#dce4ef".into(),
            caret: "#b0e3c5".into(), selection: "#385b4c".into(),
            selection_text: "#ffffff".into(), bar: "#1c2430".into(),
            status: "#9aaabd".into(), accent: "#72cf9d".into(),
            custom_css: String::new(),
        }
    }
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            background: "#ffffff".into(), text: "#20242c".into(),
            caret: "#2563eb".into(), selection: "#cfe4ff".into(),
            selection_text: "#182c47".into(), bar: "#f4f6f8".into(),
            status: "#4b5563".into(), accent: "#2563eb".into(),
            custom_css: String::new(),
        }
    }
}
impl Default for Performance {
    fn default() -> Self {
        Self {
            undo_levels: 32, max_open_kib: 1024,
            software_renderer: true,
            renderer: "auto".into(), gdk_disable: "gl,vulkan".into(), trim_idle_heap: true, single_instance: true,
        }
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            window: Window::default(), editor: Editor::default(), ui: Ui::default(),
            theme: Theme::default(), performance: Performance::default(),
            keys: BTreeMap::new(), plugins: BTreeMap::new(),
        }
    }
}

pub fn default_path() -> PathBuf {
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|s| PathBuf::from(s).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    root.join("quicknotes").join("config.toml")
}

/// Update the eight unmodified v0.2.0 palette entries in-place, preserving
/// other sections and comments instead of rewriting the full TOML document.
fn rewrite_legacy_default_palette(content: &str) -> Option<String> {
    const COLORS: [(&str, &str, &str); 8] = [
        ("background", "#151a22", "#ffffff"),
        ("text", "#dce4ef", "#20242c"),
        ("caret", "#b0e3c5", "#2563eb"),
        ("selection", "#385b4c", "#cfe4ff"),
        ("selection_text", "#ffffff", "#182c47"),
        ("bar", "#1c2430", "#f4f6f8"),
        ("status", "#9aaabd", "#4b5563"),
        ("accent", "#72cf9d", "#2563eb"),
    ];
    let mut in_theme = false;
    let mut updated = 0;
    let mut output = String::with_capacity(content.len());
    for line in content.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') { in_theme = trimmed == "[theme]"; }
        if in_theme {
            if let Some((lhs, rhs)) = line.split_once('=') {
                if let Some((_, old, new)) = COLORS.iter().find(|(key, _, _)| *key == lhs.trim()) {
                    let rhs_start = rhs.find(|c| c == '"' || c == '\'');
                    if let Some(start) = rhs_start {
                        let quote = rhs.as_bytes()[start] as char;
                        if let Some(end) = rhs[start + 1..].find(quote) {
                            let val_end = start + 1 + end;
                            if &rhs[start + 1..val_end] == *old {
                                output.push_str(lhs);
                                output.push('=');
                                output.push_str(&rhs[..start + 1]);
                                output.push_str(new);
                                output.push_str(&rhs[val_end..]);
                                updated += 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        output.push_str(line);
    }
    (updated == COLORS.len()).then_some(output)
}

pub fn load_or_create(path: &Path) -> Result<Config, String> {
    if !path.exists() {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        fs::write(path, include_str!("../config.example.toml"))
            .map_err(|e| format!("{}: {e}", path.display()))?;

        eprintln!("Created initial configuration: {}", path.display());
    }
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut config: Config = toml::from_str(&content)
        .map_err(|e| format!("Invalid {}: {e}", path.display()))?;
    if config.theme == Theme::legacy_default() {
        config.theme = Theme::default();
        if let Some(patched) = rewrite_legacy_default_palette(&content) {
            if let Err(e) = fs::write(path, patched) {
                eprintln!("Could not persist light theme to {}: {e}", path.display());
            } else {
                eprintln!("Migrated old default dark palette to white: {}", path.display());
            }
        } else {
            eprintln!("Legacy palette detected, showing white. Edit {} to persist it.", path.display());
        }
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_config_parses() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.window.width, 1060);
        assert!(config.plugins.is_empty());
        assert_eq!(config.theme.background, "#ffffff");
        assert_eq!(config.performance.undo_levels, 32);
    }

    #[test]
    fn missing_fields_keep_defaults() {
        let config: Config = toml::from_str("[editor]\nfont_size = 15\n").unwrap();
        assert_eq!(config.editor.font_size, 15);
        assert_eq!(config.window.height, 730);
        assert_eq!(config.editor.tab_width, 4);
        assert!(config.performance.software_renderer);
        assert_eq!(config.performance.renderer, "auto");
        assert!(config.performance.trim_idle_heap);
    }

    #[test]
    fn legacy_default_palette_migration_preserves_other_settings() {
        let original = r#"# note
[theme]
background = '#151a22'
text = '#dce4ef'
caret = '#b0e3c5'
selection = '#385b4c'
selection_text = '#ffffff'
bar = '#1c2430'
status = '#9aaabd'
accent = '#72cf9d'
custom_css = ''
[plugins.foo]
enabled = true
"#;
        let patched = rewrite_legacy_default_palette(original).expect("must migrate");
        assert!(patched.contains("background = '#ffffff'"));
        assert!(patched.contains("selection_text = '#182c47'"));
        assert!(patched.contains("[plugins.foo]\nenabled = true"));
        assert!(patched.contains("# note"));
    }
}

