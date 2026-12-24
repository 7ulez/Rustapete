//! omawall – schneller Wallpaper-Wechsler im Omarchy-Stil.
#![windows_subsystem = "windows"]

mod app;
mod config;
mod desktop;
mod gfx;
mod glow;
mod library;
mod loader;
mod media;
mod online;
mod picker;
mod scene;
mod shell;
mod win;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "bild") {
        std::process::exit(render(&args[1..]));
    }
    let command = match args.first().map(String::as_str) {
        None => String::new(),
        Some("set") => match args.get(1).and_then(|p| std::path::absolute(p).ok()) {
            Some(path) => format!("set {}", path.display()),
            None => String::new(),
        },
        Some("effect") => format!("effect {}", args.get(1).map_or("aus", String::as_str)),
        Some(other) => other.to_string(),
    };

    // Läuft omawall schon, bekommt die laufende Instanz den Befehl.
    let Some(_guard) = win::single_instance() else {
        win::send_to_running(if command.is_empty() { "pick" } else { &command });
        return;
    };
    if command == "quit" {
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let Err(e) = app::run(&command) {
        config::log(&format!("Abbruch: {e}"));
        win::message_box(&format!("omawall konnte nicht starten:\n{e}"));
    }
}

/// `omawall bild <szene> <ziel.png> [sekunde] [breite] [höhe] [bild]`: Standbild einer Szene, hilfreich beim Schreiben eigener.
/// Effekte brauchen ein Bild, über dem sie liegen.
fn render(args: &[String]) -> i32 {
    let number = |n: usize, default: u32| args.get(n).and_then(|a| a.parse().ok()).unwrap_or(default);
    let (Some(scene), Some(to)) = (args.first(), args.get(1)) else { return 2 };
    let (width, height) = (number(3, 1280), number(4, 720));
    let under = args.get(5).and_then(|file| image::open(file).ok()).map(|image| {
        let mut bgra = image.resize_to_fill(width, height, image::imageops::FilterType::Triangle).into_rgba8().into_raw();
        bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        loader::Frame { width, height, bgra, delay: std::time::Duration::ZERO }
    });
    let frame = scene::preview(scene.as_ref(), width, height, number(2, 20) as f64, under.as_ref());
    let saved = frame.and_then(|mut f| {
        for pixel in f.bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        image::save_buffer(to, &f.bgra, f.width, f.height, image::ColorType::Rgba8).map_err(|e| e.to_string())
    });
    match saved {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{scene}: {e}");
            config::log(&format!("Szene {scene}: {e}"));
            1
        }
    }
}
