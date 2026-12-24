use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

const PARALLAX: f32 = 0.05;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    /// Ordner mit Hintergrundbildern. Unterordner erscheinen als "Themes".
    pub folders: Vec<PathBuf>,
    /// "grow", "wipe", "fade" oder "none"
    pub transition: String,
    pub transition_ms: u64,
    /// Videos anhalten, wenn ein maximiertes Fenster den Monitor verdeckt.
    pub pause_when_covered: bool,
    /// Bilder pro Sekunde für Echtzeit-Szenen.
    pub scene_fps: u32,
    /// Wie weit der Hintergrund der Maus folgt, als Anteil der Bildbreite. 0 = aus.
    pub parallax: f32,
    /// Der Schalter in Auswahl und Tray.
    pub parallax_enabled: bool,
    pub hotkey_picker: String,
    pub hotkey_next: String,
    pub hotkey_prev: String,
    pub hotkey_random: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            folders: vec![home().join("Pictures").join("Wallpapers")],
            transition: "grow".into(),
            transition_ms: 350,
            pause_when_covered: true,
            scene_fps: 60,
            parallax: PARALLAX,
            parallax_enabled: true,
            hotkey_picker: "Ctrl+Alt+W".into(),
            hotkey_next: "Ctrl+Alt+Right".into(),
            hotkey_prev: "Ctrl+Alt+Left".into(),
            hotkey_random: "Ctrl+Alt+R".into(),
        }
    }
}

impl Config {
    pub fn parallax_on(&self) -> bool {
        self.parallax_enabled && self.parallax > 0.0
    }

    /// Umschalten und in der `config.toml` merken; der Rest der Datei bleibt, wie er ist.
    pub fn set_parallax(&mut self, on: bool) {
        self.parallax_enabled = on;
        let mut text = std::fs::read_to_string(config_path()).unwrap_or_default();
        text = with_line(&text, "parallax_enabled", if on { "true" } else { "false" });
        if on && self.parallax <= 0.0 {
            self.parallax = PARALLAX;
            text = with_line(&text, "parallax", &PARALLAX.to_string());
        }
        if let Err(e) = std::fs::write(config_path(), text) {
            log(&format!("config.toml nicht gespeichert: {e}"));
        }
    }
}

/// `key = value` ersetzen oder anhängen; Kommentare bleiben stehen.
fn with_line(text: &str, key: &str, value: &str) -> String {
    let mut out = String::new();
    let mut found = false;
    for line in text.lines() {
        match line.split_once('=') {
            Some((name, rest)) if name.trim() == key => {
                found = true;
                out.push_str(&format!("{key} = {value}"));
                if let Some((_, comment)) = rest.split_once('#') {
                    out.push_str(&format!("  #{comment}"));
                }
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    if !found {
        out.push_str(&format!("{key} = {value}\n"));
    }
    out
}

/// Zuletzt gewähltes Bild je Monitor.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    /// Über alle Monitore gestrecktes Bild; geht `monitors` vor.
    pub span: Option<PathBuf>,
    /// Umgebungslicht: nur der Hauptmonitor zeigt ein Bild, die anderen leuchten in dessen Farben.
    pub ambient: bool,
    pub monitors: BTreeMap<String, PathBuf>,
    /// Effekt je Bild.
    pub effects: BTreeMap<PathBuf, String>,
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}

pub fn dir() -> PathBuf {
    home().join(".config").join("omawall")
}

pub fn config_path() -> PathBuf {
    dir().join("config.toml")
}

pub fn load() -> Config {
    let _ = std::fs::create_dir_all(dir());
    let config = match std::fs::read_to_string(config_path()) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
            log(&format!("config.toml fehlerhaft, nutze Standardwerte: {e}"));
            Config::default()
        }),
        Err(_) => {
            let config = Config::default();
            if let Ok(text) = toml::to_string_pretty(&config) {
                let _ = std::fs::write(config_path(), text);
            }
            config
        }
    };
    if let Some(first) = config.folders.first() {
        let _ = std::fs::create_dir_all(first);
    }
    config
}

pub fn load_state() -> State {
    std::fs::read_to_string(dir().join("state.toml"))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &State) {
    if let Ok(text) = toml::to_string_pretty(state) {
        let _ = std::fs::write(dir().join("state.toml"), text);
    }
}

pub fn log(message: &str) {
    let _ = std::fs::create_dir_all(dir());
    let path = dir().join("omawall.log");
    // Log klein halten.
    let too_big = std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!too_big)
        .truncate(too_big)
        .open(path);
    if let Ok(mut file) = file {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(file, "[{secs}] {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_keeps_the_rest_of_the_file() {
        let text = "# meins\nparallax = 0.08  # stark\nfolders = ['C:\\a=b']\n";
        let off = with_line(text, "parallax_enabled", "false");
        assert_eq!(off, format!("{text}parallax_enabled = false\n"));
        assert_eq!(with_line(&off, "parallax_enabled", "true"), format!("{text}parallax_enabled = true\n"));
        assert_eq!(with_line(text, "parallax", "0.05"), text.replace("0.08", "0.05"));
        let config: Config = toml::from_str(&off).unwrap();
        assert!(!config.parallax_on() && config.parallax == 0.08);
    }
}
