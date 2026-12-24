//! Dekodiert im Hintergrund, damit ein Wechsel nie die Oberfläche blockiert.
use crate::library::{self, Kind};
use crate::online::{self, Remote};
use crate::scene;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::{MFCreateSourceReaderFromURL, MF_MT_FRAME_SIZE, MF_SOURCE_READER_FIRST_VIDEO_STREAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_LOADED: u32 = WM_APP + 1;
/// Obergrenze für die Frames eines GIFs im Grafikspeicher.
const GIF_BUDGET: u64 = 768 * 1024 * 1024;

/// Kantenlänge der Vorschaubilder.
const THUMB: i32 = 1280;
const THUMB_THREADS: usize = 4;
const PREVIEW_THREADS: usize = 6;

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub delay: Duration,
}

pub enum Loaded {
    Media(PathBuf, Result<Vec<Frame>, String>),
    Scene(PathBuf, Result<scene::Code, String>),
    /// Vorschaubild und Auflösung des Originals.
    Thumb(PathBuf, Option<Frame>, Option<(u32, u32)>),
    Download(PathBuf, Result<(), String>),
}

/// Wartende Online-Vorschauen; die zuletzt gewünschte kommt zuerst dran.
#[derive(Default)]
struct Previews {
    jobs: Mutex<Vec<(PathBuf, Remote)>>,
    ready: Condvar,
}

pub struct Loader {
    media: Sender<(PathBuf, Kind, u32)>,
    thumbs: Sender<(PathBuf, PathBuf, Option<PathBuf>)>,
    previews: Arc<Previews>,
    finished: Sender<Loaded>,
    notify: isize,
    pub results: Receiver<Loaded>,
}

impl Loader {
    pub fn new(notify: HWND) -> Loader {
        let notify = notify.0 as isize;
        let wake = move || unsafe {
            let _ = PostMessageW(HWND(notify as *mut _), WM_LOADED, WPARAM(0), LPARAM(0));
        };
        let (result_tx, results) = channel();

        let (media, media_rx) = channel::<(PathBuf, Kind, u32)>();
        let tx = result_tx.clone();
        std::thread::spawn(move || {
            for (path, kind, max_side) in media_rx {
                if kind == Kind::Scene {
                    let code = scene::read(&path);
                    if tx.send(Loaded::Scene(path, code)).is_err() {
                        break;
                    }
                    wake();
                    continue;
                }
                let frames = match kind {
                    Kind::Gif => gif(&path),
                    Kind::Layers => layers(&path, max_side),
                    _ => still(&path, max_side),
                };
                if tx.send(Loaded::Media(path, frames)).is_err() {
                    break;
                }
                wake();
            }
        });

        let (thumbs, thumb_rx) = channel::<(PathBuf, PathBuf, Option<PathBuf>)>();
        let thumb_rx = Arc::new(Mutex::new(thumb_rx));
        for _ in 0..THUMB_THREADS {
            let (jobs, tx) = (thumb_rx.clone(), result_tx.clone());
            std::thread::spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                }
                loop {
                    let job = jobs.lock().map(|rx| rx.recv());
                    let Ok(Ok((path, from, effect))) = job else { break };
                    // Ordner hätten sonst nur ein Ordnersymbol.
                    let shell = if from.is_dir() || library::kind(&from) == Some(Kind::Scene) { None } else { shell_thumbnail(&from) };
                    let mut thumb = shell.or_else(|| image_thumbnail(&from));
                    if let (Some(plain), Some(effect)) = (&thumb, effect) {
                        thumb = scene::overlay(&effect, plain).ok().or(thumb);
                    }
                    let size = dimensions(&path);
                    if tx.send(Loaded::Thumb(path, thumb, size)).is_err() {
                        break;
                    }
                    wake();
                }
            });
        }

        let previews = Arc::new(Previews::default());
        for _ in 0..PREVIEW_THREADS {
            let (previews, tx) = (previews.clone(), result_tx.clone());
            std::thread::spawn(move || loop {
                let Ok(jobs) = previews.jobs.lock() else { break };
                let Ok(mut jobs) = previews.ready.wait_while(jobs, |j| j.is_empty()) else { break };
                let Some((path, remote)) = jobs.pop() else { continue };
                drop(jobs);
                let thumb = online::preview(&remote).ok().and_then(|cached| image_thumbnail(&cached));
                if tx.send(Loaded::Thumb(path, thumb, Some(remote.size))).is_err() {
                    break;
                }
                wake();
            });
        }

        Loader { media, thumbs, previews, finished: result_tx, notify, results }
    }

    pub fn load(&self, path: &Path, kind: Kind, max_side: u32) {
        let _ = self.media.send((path.to_path_buf(), kind, max_side));
    }

    pub fn online_preview(&self, path: &Path, remote: &Remote) {
        if let Ok(mut jobs) = self.previews.jobs.lock() {
            jobs.push((path.to_path_buf(), remote.clone()));
            self.previews.ready.notify_one();
        }
    }

    /// Noch nicht begonnene Vorschauen verwerfen.
    pub fn forget_previews(&self) {
        if let Ok(mut jobs) = self.previews.jobs.lock() {
            jobs.clear();
        }
    }

    pub fn download(&self, remote: Remote, to: PathBuf) {
        let (tx, notify) = (self.finished.clone(), self.notify);
        std::thread::spawn(move || {
            let result = online::download(&remote, &to);
            if tx.send(Loaded::Download(to, result)).is_ok() {
                unsafe {
                    let _ = PostMessageW(HWND(notify as *mut _), WM_LOADED, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    /// Vorschau für `path`, gelesen aus `from` (bei Videos das beiliegende Standbild).
    pub fn thumbnail(&self, path: &Path, from: &Path, effect: Option<&String>) {
        let effect = effect.map(|name| scene::effect_path(name));
        let _ = self.thumbs.send((path.to_path_buf(), from.to_path_buf(), effect));
    }
}

fn frame(mut image: RgbaImage, delay: Duration) -> Frame {
    for pixel in image.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let (width, height) = image.dimensions();
    Frame { width, height, bgra: image.into_raw(), delay }
}

fn fit(width: u32, height: u32, max_side: u32) -> Option<(u32, u32)> {
    let long = width.max(height);
    (long > max_side).then(|| {
        let scale = max_side as f64 / long as f64;
        (((width as f64 * scale) as u32).max(1), ((height as f64 * scale) as u32).max(1))
    })
}

fn open(path: &Path) -> Result<DynamicImage, String> {
    image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())
}

fn still(path: &Path, max_side: u32) -> Result<Vec<Frame>, String> {
    let mut image = open(path)?;
    if let Some((w, h)) = fit(image.width(), image.height(), max_side) {
        image = image.resize_exact(w, h, FilterType::CatmullRom);
    }
    Ok(vec![frame(image.into_rgba8(), Duration::ZERO)])
}

/// Ebenen mit vormultipliziertem Alpha, damit Kanten beim Filtern sauber bleiben.
fn layers(path: &Path, max_side: u32) -> Result<Vec<Frame>, String> {
    let files = library::layers(path);
    if files.is_empty() {
        return Err("keine Ebenen im Ordner".into());
    }
    std::thread::scope(|scope| {
        let jobs: Vec<_> = files.iter().map(|file| scope.spawn(move || still(file, max_side))).collect();
        let mut frames = Vec::new();
        for job in jobs {
            let mut layer = job.join().map_err(|_| "Ebene nicht lesbar")??.remove(0);
            for p in layer.bgra.chunks_exact_mut(4) {
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
            frames.push(layer);
        }
        Ok(frames)
    })
}

fn gif_frames(path: &Path) -> Result<image::Frames<'static>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    Ok(decoder.into_frames())
}

fn gif(path: &Path) -> Result<Vec<Frame>, String> {
    // Erst zählen, dann so verkleinern, dass alle Frames ins Budget passen.
    let (width, height) = image::image_dimensions(path).map_err(|e| e.to_string())?;
    let count = gif_frames(path)?.take_while(Result::is_ok).count().max(1) as u64;
    let bytes = width as u64 * height as u64 * 4 * count;
    let scale = (GIF_BUDGET as f64 / bytes as f64).sqrt().min(1.0);
    let w = ((width as f64 * scale) as u32).max(1);
    let h = ((height as f64 * scale) as u32).max(1);

    let mut frames = Vec::new();
    for next in gif_frames(path)? {
        let Ok(next) = next else { break };
        let (num, den) = next.delay().numer_denom_ms();
        let mut delay = Duration::from_millis((num / den.max(1)) as u64);
        // Wie Browser: unsinnig kurze Zeiten auf 100 ms.
        if delay < Duration::from_millis(20) {
            delay = Duration::from_millis(100);
        }
        let mut image = next.into_buffer();
        if scale < 1.0 {
            image = image::imageops::resize(&image, w, h, FilterType::Triangle);
        }
        frames.push(frame(image, delay));
    }
    if frames.is_empty() {
        return Err("GIF ohne Frames".into());
    }
    Ok(frames)
}

/// Explorer-Vorschaubild: schnell, zwischengespeichert und auch für Videos.
fn shell_thumbnail(path: &Path) -> Option<Frame> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bitmap = factory.GetImage(SIZE { cx: THUMB, cy: THUMB }, SIIGBF_BIGGERSIZEOK).ok()?;
        let mut info = BITMAP::default();
        let size = std::mem::size_of::<BITMAP>() as i32;
        let mut result = None;
        if GetObjectW(bitmap, size, Some(&mut info as *mut _ as *mut _)) != 0 && info.bmWidth > 0 && info.bmHeight > 0 {
            let (width, height) = (info.bmWidth as u32, info.bmHeight as u32);
            let mut header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: info.bmWidth,
                    biHeight: -info.bmHeight,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (width * height * 4) as usize];
            let dc = CreateCompatibleDC(None);
            let lines = GetDIBits(dc, bitmap, 0, height, Some(bgra.as_mut_ptr() as *mut _), &mut header, DIB_RGB_COLORS);
            let _ = DeleteDC(dc);
            if lines != 0 {
                for pixel in bgra.chunks_exact_mut(4) {
                    pixel[3] = 255;
                }
                result = Some(Frame { width, height, bgra, delay: Duration::ZERO });
            }
        }
        let _ = DeleteObject(bitmap);
        result
    }
}

/// Auflösung aus dem Dateikopf, ohne das Bild zu dekodieren.
fn dimensions(path: &Path) -> Option<(u32, u32)> {
    match library::kind(path)? {
        Kind::Still | Kind::Gif => {
            image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
        }
        Kind::Scene => None,
        Kind::Layers => dimensions(library::layers(path).first()?),
        Kind::Video => unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?;
            let format = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0).ok()?;
            let size = format.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
            Some(((size >> 32) as u32, size as u32))
        },
    }
}

fn image_thumbnail(path: &Path) -> Option<Frame> {
    if library::kind(path) == Some(Kind::Scene) {
        return scene::preview(path, THUMB as u32, THUMB as u32 * 9 / 16, 20.0, None).ok();
    }
    if library::kind(path) == Some(Kind::Layers) {
        let mut result: Option<RgbaImage> = None;
        for file in library::layers(path) {
            let layer = open(&file).ok()?.thumbnail(THUMB as u32, THUMB as u32).into_rgba8();
            match &mut result {
                Some(below) => image::imageops::overlay(below, &layer, 0, 0),
                None => result = Some(layer),
            }
        }
        return result.map(|image| frame(image, Duration::ZERO));
    }
    let image = open(path).ok()?.thumbnail(THUMB as u32, THUMB as u32);
    Some(frame(image.into_rgba8(), Duration::ZERO))
}
