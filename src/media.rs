//! Eine Quelle ist ein Standbild, ein GIF oder ein Video (Media Foundation, Hardware-Decoding).
use crate::gfx::{Gfx, Surface, Texture, View};
use crate::library::Kind;
use crate::loader::Frame;
use crate::scene::Scene;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, Result, BSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub enum Source {
    Still(Texture),
    /// Ebenen von hinten nach vorn.
    Layers(Vec<Texture>),
    Gif { frames: Vec<(Texture, Duration)>, index: usize, due: Instant, paused: bool },
    Video(Video),
    Scene(Scene),
}

impl Source {
    pub fn from_frames(gfx: &Gfx, frames: Vec<Frame>, kind: Kind) -> Result<Source> {
        let mut textures = Vec::with_capacity(frames.len());
        for frame in &frames {
            textures.push((gfx.texture(frame.width, frame.height, Some(&frame.bgra))?, frame.delay));
        }
        Ok(if kind == Kind::Layers {
            Source::Layers(textures.into_iter().map(|(t, _)| t).collect())
        } else if textures.len() == 1 {
            Source::Still(textures.remove(0).0)
        } else {
            let due = Instant::now() + textures[0].1;
            Source::Gif { frames: textures, index: 0, due, paused: false }
        })
    }

    pub fn texture(&self) -> Option<&Texture> {
        match self {
            Source::Still(texture) => Some(texture),
            Source::Layers(layers) => layers.first(),
            Source::Gif { frames, index, .. } => Some(&frames[*index].0),
            Source::Video(video) => video.has_frame.then_some(video.texture.as_ref()).flatten(),
            Source::Scene(_) => None,
        }
    }

    /// Gibt es schon etwas zu zeigen?
    pub fn ready(&self) -> bool {
        matches!(self, Source::Scene(_)) || self.texture().is_some()
    }

    /// Zeichnen; bei Ebenen wandern die vorderen weiter als die hinteren.
    pub fn draw(&self, gfx: &Gfx, surface: &Surface, view: &View, blend: (f32, f32), margin: f32, look: [f32; 2]) {
        if let Source::Scene(scene) = self {
            scene.draw(gfx, view, blend, look);
        } else if let Source::Layers(layers) = self {
            let last = (layers.len() - 1).max(1) as f32;
            for (i, texture) in layers.iter().enumerate() {
                let depth = 0.1 + 0.9 * i as f32 / last;
                gfx.draw(surface, view, texture, true, blend, margin, look.map(|v| v * depth));
            }
        } else if let Some(texture) = self.texture() {
            gfx.draw(surface, view, texture, false, blend, margin, look);
        }
    }

    /// Nächsten Frame holen. `true`, wenn sich das Bild geändert hat.
    pub fn update(&mut self, gfx: &Gfx, now: Instant) -> bool {
        match self {
            Source::Still(_) | Source::Layers(_) => false,
            Source::Gif { frames, index, due, .. } => {
                if now < *due {
                    return false;
                }
                *index = (*index + 1) % frames.len();
                *due += frames[*index].1;
                if *due < now {
                    *due = now + frames[*index].1;
                }
                true
            }
            Source::Video(video) => video.update(gfx),
            Source::Scene(scene) => scene.update(now),
        }
    }

    /// Wann `update` wieder gebraucht wird.
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        match self {
            Source::Still(_) | Source::Layers(_) => None,
            Source::Gif { due, paused, .. } => (!paused).then_some(*due),
            Source::Video(video) => (!video.paused || !video.has_frame).then(|| now + Duration::from_millis(5)),
            Source::Scene(scene) => scene.next_wake(),
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        match self {
            Source::Video(video) => video.set_paused(paused),
            Source::Scene(scene) => scene.set_paused(paused),
            Source::Gif { due, paused: was, .. } => {
                // Nur beim Fortsetzen nachziehen, sonst käme nie der nächste Frame.
                if *was && !paused {
                    *due = Instant::now();
                }
                *was = paused;
            }
            Source::Still(_) | Source::Layers(_) => {}
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Source::Video(v) if v.error.load(Ordering::Relaxed) != 0)
    }
}

#[implement(IMFMediaEngineNotify)]
struct Notify {
    error: Arc<AtomicU32>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, _param2: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.error.store((param1 as u32).max(1), Ordering::Relaxed);
        }
        Ok(())
    }
}

pub struct Video {
    engine: IMFMediaEngine,
    texture: Option<Texture>,
    has_frame: bool,
    last_time: i64,
    paused: bool,
    pub error: Arc<AtomicU32>,
}

/// Gemeinsamer Unterbau für alle Videos.
pub struct VideoFactory {
    factory: IMFMediaEngineClassFactory,
    manager: IMFDXGIDeviceManager,
}

impl VideoFactory {
    pub fn new(gfx: &Gfx) -> Result<VideoFactory> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gfx.device, token)?;
            let factory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(VideoFactory { factory, manager })
        }
    }

    /// Stummes Video in Endlosschleife.
    pub fn open(&self, path: &Path) -> Result<Video> {
        unsafe {
            let error = Arc::new(AtomicU32::new(0));
            let notify: IMFMediaEngineNotify = Notify { error: error.clone() }.into();
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.unwrap();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &self.manager.cast::<windows::core::IUnknown>()?)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let engine = self.factory.CreateInstance(MF_MEDIA_ENGINE_FORCEMUTE.0 as u32, &attributes)?;
            engine.SetLoop(true)?;
            engine.SetAutoPlay(true)?;
            engine.SetMuted(true)?;
            engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(Video { engine, texture: None, has_frame: false, last_time: i64::MIN, paused: false, error })
        }
    }
}

impl Video {
    fn update(&mut self, gfx: &Gfx) -> bool {
        unsafe {
            // Ein pausiertes Video braucht trotzdem seinen ersten Frame.
            if self.paused && self.has_frame {
                return false;
            }
            let Ok(time) = self.engine.OnVideoStreamTick() else { return false };
            if time == self.last_time || time < 0 {
                return false;
            }
            if self.texture.is_none() {
                let (mut width, mut height) = (0u32, 0u32);
                if self.engine.GetNativeVideoSize(Some(&mut width), Some(&mut height)).is_err() || width == 0 || height == 0 {
                    return false;
                }
                self.texture = gfx.texture(width, height, None).ok();
            }
            let Some(texture) = &self.texture else { return false };
            let area = RECT { left: 0, top: 0, right: texture.width as i32, bottom: texture.height as i32 };
            if self.engine.TransferVideoFrame(&texture.texture, None, &area, None).is_err() {
                return false;
            }
            self.last_time = time;
            self.has_frame = true;
            true
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        unsafe {
            let _ = if paused { self.engine.Pause() } else { self.engine.Play() };
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
