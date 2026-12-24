use crate::online::Remote;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Still,
    Gif,
    Video,
    /// Ordner `Name.parallax` mit Ebenen (01.png hinten … nach vorn).
    Layers,
    /// Echtzeit-Szene: `Name.szene` mit Shader-Code.
    Scene,
}

pub fn kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "bmp" | "webp" => Some(Kind::Still),
        "gif" => Some(Kind::Gif),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "wmv" | "avi" => Some(Kind::Video),
        "szene" => Some(Kind::Scene),
        "parallax" => Some(Kind::Layers),
        _ => None,
    }
}

/// Bilddateien eines `.parallax`-Ordners, von hinten nach vorn.
pub fn layers(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut files: Vec<PathBuf> = entries.filter(|p| kind(p) == Some(Kind::Still)).collect();
    files.sort();
    files
}

#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    /// Name des obersten Unterordners, sonst leer.
    pub theme: String,
    pub kind: Kind,
    /// Gleichnamiges Standbild zu einem Video (Omarchy legt es als Vorschau daneben).
    pub poster: Option<PathBuf>,
    /// Kommt schon unter einem anderen Theme vor; in „Alle“ ausgeblendet.
    pub repeat: bool,
    /// Liegt noch nicht auf der Platte, `path` ist dann das Ziel.
    pub remote: Option<Remote>,
}

impl Item {
    pub fn is(&self, path: &Path) -> bool {
        self.path == path || self.poster.as_deref() == Some(path)
    }
}

pub fn scan(folders: &[PathBuf]) -> Vec<Item> {
    let mut items = Vec::new();
    for folder in folders {
        walk(folder, "", 0, &mut items);
    }
    items.sort_by_cached_key(|i| (i.theme.to_lowercase(), i.name.to_lowercase()));
    items.dedup_by(|a, b| a.path == b.path);
    merge_posters(&mut items);
    mark_repeats(&mut items);
    items
}

/// `x.mp4` und `x.webp` sind derselbe Hintergrund: nur das Video behalten.
fn merge_posters(items: &mut Vec<Item>) {
    let videos: HashMap<PathBuf, PathBuf> = items
        .iter()
        .filter(|i| i.kind == Kind::Video)
        .map(|i| (i.path.with_extension(""), i.path.clone()))
        .collect();
    let mut posters = HashMap::new();
    items.retain(|i| match videos.get(&i.path.with_extension("")) {
        Some(video) if i.kind == Kind::Still => {
            posters.insert(video.clone(), i.path.clone());
            false
        }
        _ => true,
    });
    for item in items {
        item.poster = posters.remove(&item.path);
    }
}

fn mark_repeats(items: &mut [Item]) {
    // Omarchy zeichnet für jedes Theme dasselbe Logo in anderen Farben.
    let mut logo_seen = false;
    for item in items.iter_mut() {
        if item.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-') == "omarchy" {
            item.repeat = logo_seen;
            logo_seen = true;
        }
    }
    // Inhaltsgleiche Dateien; gelesen wird nur bei gleicher Größe.
    let mut sizes: HashMap<u64, Vec<(usize, PathBuf)>> = HashMap::new();
    for (n, item) in items.iter().enumerate().filter(|(_, i)| i.kind != Kind::Layers && !i.repeat) {
        for path in [Some(&item.path), item.poster.as_ref()].into_iter().flatten() {
            if let Ok(meta) = std::fs::metadata(path) {
                sizes.entry(meta.len()).or_default().push((n, path.clone()));
            }
        }
    }
    for group in sizes.into_values().filter(|g| g.len() > 1) {
        let mut seen: Vec<(usize, Vec<u8>)> = Vec::new();
        for (n, path) in group {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            match seen.iter_mut().find(|(_, b)| *b == bytes) {
                Some((first, _)) if items[n].kind == Kind::Video && items[*first].kind != Kind::Video => {
                    items[*first].repeat = true;
                    *first = n;
                }
                Some((first, _)) if *first != n => items[n].repeat = true,
                Some(_) => {}
                None => seen.push((n, bytes)),
            }
        }
    }
}

fn walk(dir: &Path, theme: &str, depth: u8, out: &mut Vec<Item>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_dir() && kind(&path) != Some(Kind::Layers) {
            if depth < 3 && !name.starts_with('.') {
                let theme = if theme.is_empty() { name.as_str() } else { theme };
                walk(&path, theme, depth + 1, out);
            }
        } else if let Some(kind) = kind(&path).filter(|k| file_type.is_dir() == (*k == Kind::Layers)) {
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name);
            out.push(Item { path, name, theme: theme.to_string(), kind, poster: None, repeat: false, remote: None });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicates_are_merged() {
        let root = std::env::temp_dir().join(format!("omawall-test-{}", std::process::id()));
        for (file, content) in [
            ("a/1-x.mp4", "video"),
            ("a/1-x.webp", "poster"),
            ("a/omarchy.webp", "logo-a"),
            ("b/omarchy.webp", "logo-b"),
            ("b/copy.webp", "poster"),
            ("b/other.webp", "banane"),
            ("b/tief.parallax/01.png", "e1"),
            ("b/tief.parallax/02.png", "e2"),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let items = scan(&[root.clone()]);
        let list: Vec<(&str, bool)> = items.iter().map(|i| (i.name.as_str(), i.repeat)).collect();
        let layers = layers(&root.join("b/tief.parallax")).len();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            list,
            [("1-x", false), ("omarchy", false), ("copy", true), ("omarchy", true), ("other", false), ("tief", false)]
        );
        assert!(items[0].is(&root.join("a/1-x.webp")));
        assert_eq!(layers, 2);
    }
}
