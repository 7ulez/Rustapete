//! Bilder aus der Sammlung dharmx/walls, die Omarchy im Handbuch empfiehlt,
//! und animierte Hintergründe, vor allem frei lizenzierte Videos von Wikimedia Commons.
//! Gezeigt werden kleine Vorschauen; das Original kommt erst auf Klick.
use crate::config;
use crate::library::{self, Item, Kind};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

pub const THEME: &str = "Online";
pub const LIVE: &str = "Online-Animiert";
/// Fester Stand der Sammlung, damit Liste und Adressen zusammenpassen.
const BASE: &str = "raw.githubusercontent.com/dharmx/walls/e8d8a42e4fbecb2cf9619995edbc7ce19610bbd8";
/// Zeilen `kategorie/datei<Tab>bytes<Tab>BREITExHÖHE`
const CATALOG: &str = include_str!("online.txt");
/// Wie oben, dazu `<Tab>vorschau<Tab>original<Tab>urheber, lizenz`
const LIVE_CATALOG: &str = include_str!("live.txt");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// So beginnt jede WebM-Datei.
const WEBM: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];

#[derive(Clone)]
pub struct Remote {
    /// Pfad innerhalb der Sammlung.
    pub file: String,
    pub bytes: u64,
    pub size: (u32, u32),
    preview: String,
    source: String,
    /// Urheber und Lizenz, falls bekannt.
    pub credit: String,
}

impl Remote {
    pub fn category(&self) -> &str {
        self.file.split('/').next().unwrap_or_default()
    }
}

/// Alles, was noch nicht unter `<Bilderordner>/walls` liegt.
pub fn catalog(folder: &Path) -> Vec<Item> {
    let root = folder.join("walls");
    let entries = CATALOG.lines().map(|l| (THEME, l)).chain(LIVE_CATALOG.lines().map(|l| (LIVE, l)));
    entries.filter_map(|(theme, line)| entry(&root, theme, line)).filter(|i| !i.path.exists()).collect()
}

fn entry(root: &Path, theme: &str, line: &str) -> Option<Item> {
    let mut fields = line.split('\t');
    let file = fields.next()?;
    let bytes = fields.next()?.parse().ok()?;
    let (width, height) = fields.next()?.split_once('x')?;
    let remote = Remote {
        file: file.to_string(),
        bytes,
        size: (width.parse().ok()?, height.parse().ok()?),
        preview: match fields.next() {
            Some(url) => url.to_string(),
            None => format!("https://wsrv.nl/?url={BASE}/{}&w=768&output=jpg&q=80", encode(file)),
        },
        source: match fields.next() {
            Some(url) => url.to_string(),
            None => format!("https://{BASE}/{}", encode(file)),
        },
        credit: fields.next().unwrap_or_default().to_string(),
    };
    let path = root.join(file.replace('/', "\\"));
    let kind = library::kind(&path)?;
    let name = path.file_stem()?.to_string_lossy().trim_start_matches("a_").to_string();
    // Beim Laden eines Videos kommt die Vorschau als Standbild mit.
    let poster = (kind == Kind::Video).then(|| path.with_extension("jpg"));
    Some(Item { path, name, theme: theme.into(), kind, poster, repeat: false, remote: Some(remote) })
}

/// Kleine Vorschau; beim ersten Mal geladen, danach aus dem Cache.
pub fn preview(remote: &Remote) -> Result<PathBuf, String> {
    let cached = config::dir().join("previews").join(remote.file.replace('/', "~")).with_extension("jpg");
    if !cached.is_file() {
        fetch(&remote.preview, &cached, 4 << 20)?;
    }
    Ok(cached)
}

/// Original in den Bilderordner laden.
pub fn download(remote: &Remote, to: &Path) -> Result<(), String> {
    if to.is_file() {
        return Ok(());
    }
    fetch(&remote.source, to, 160 << 20)?;
    if library::kind(to) == Some(Kind::Video) {
        if let Ok(poster) = preview(remote) {
            let _ = std::fs::copy(poster, to.with_extension("jpg"));
        }
    }
    Ok(())
}

fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Über das curl von Windows; erst wenn die Datei wirklich ein Bild oder Video ist, bekommt sie ihren Namen.
fn fetch(url: &str, to: &Path, limit: u64) -> Result<(), String> {
    // Wikimedia erlaubt höchstens zwei gleichzeitige Abrufe.
    static SLOTS: [Mutex<()>; 2] = [Mutex::new(()), Mutex::new(())];
    static TURN: AtomicUsize = AtomicUsize::new(0);
    let slot = &SLOTS[TURN.fetch_add(1, Ordering::Relaxed) % 2];
    let _slot = url.contains(".wikimedia.org/").then(|| slot.lock());
    let folder = to.parent().ok_or("kein Ordner")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let result = Command::new(system.join("System32").join("curl.exe"))
        .args(["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "8", "--max-time", "300"])
        // Wikimedia bremst viele Anfragen kurz aus; curl wartet dann so lange wie verlangt.
        .args(["--retry", "2", "--retry-max-time", "60", "-A", "omawall/0.1"])
        .args(["--max-filesize", &limit.to_string(), "-o"])
        .arg(&part)
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())
        .and_then(|out| {
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if library::kind(to) == Some(Kind::Video) {
                let mut start = [0u8; 4];
                std::fs::File::open(&part).and_then(|mut f| f.read_exact(&mut start)).map_err(|e| e.to_string())?;
                if start != WEBM {
                    return Err("kein WebM-Video".into());
                }
            } else {
                let reader = image::ImageReader::open(&part).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
                reader.into_dimensions().map_err(|e| format!("kein Bild: {e}"))?;
            }
            std::fs::rename(&part, to).map_err(|e| e.to_string())
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_complete() {
        let items = catalog(Path::new("Z:\\gibt-es-nicht"));
        assert_eq!(items.len(), CATALOG.lines().count() + LIVE_CATALOG.lines().count());
        for item in &items {
            let remote = item.remote.as_ref().unwrap();
            assert!(!item.name.is_empty() && remote.size.0 > 0 && remote.size.1 > 0, "{}", remote.file);
            assert!(remote.preview.starts_with("https://") && remote.source.starts_with("https://"), "{}", remote.file);
            assert_eq!(item.kind != Kind::Still, item.theme == LIVE, "{}", remote.file);
        }
        assert_eq!(encode("nord/a b's.png"), "nord/a%20b%27s.png");
    }
}
