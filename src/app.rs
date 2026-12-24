//! Zustand und Hauptschleife.
use crate::config::{self, Config, State};
use crate::desktop::{self, Host};
use crate::gfx::{Gfx, Surface, View};
use crate::glow::Glow;
use crate::library::{self, Item, Kind};
use crate::loader::{Loaded, Loader};
use crate::media::{Source, VideoFactory};
use crate::online;
use crate::picker::{Action, Picker};
use crate::scene::{self, Scene};
use crate::shell;
use crate::win::{self, Event, Monitor};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::{D2D1CreateFactory, ID2D1Factory, D2D1_FACTORY_TYPE_SINGLE_THREADED};
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::UI::WindowsAndMessaging::*;

const WARM_STILLS: usize = 6;
const POLL: Duration = Duration::from_millis(500);
const FRAME: Duration = Duration::from_millis(7);

type Shared = Rc<RefCell<Source>>;

#[derive(Clone)]
struct Layer {
    path: PathBuf,
    source: Shared,
    /// Liegt durchsichtig darüber.
    effect: Option<Shared>,
    /// Über alle Monitore gestreckt.
    span: bool,
}

impl Layer {
    fn draw(&self, gfx: &Gfx, surface: &Surface, spanned: &View, blend: (f32, f32), margin: f32, look: [f32; 2]) {
        let view = if self.span { *spanned } else { View::whole(surface) };
        self.source.borrow().draw(gfx, surface, &view, blend, margin, look);
        if let Some(effect) = &self.effect {
            effect.borrow().draw(gfx, surface, &view, blend, margin, look);
        }
    }
}

struct Screen {
    monitor: Monitor,
    /// Entsteht erst mit dem ersten Bild – bis dahin bleibt der Windows-Hintergrund sichtbar.
    output: Option<(HWND, Surface)>,
    current: Option<Layer>,
    previous: Option<Layer>,
    pending: Option<Layer>,
    wanted: Option<PathBuf>,
    started: Instant,
    switching: bool,
    dirty: bool,
    covered: bool,
    /// Geglättete Blickrichtung je Achse, -1..1.
    look: [f32; 2],
    drawn: Instant,
}

impl Screen {
    fn new(monitor: Monitor) -> Screen {
        Screen {
            monitor,
            output: None,
            current: None,
            previous: None,
            pending: None,
            wanted: None,
            started: Instant::now(),
            switching: false,
            dirty: false,
            covered: false,
            look: [0.0; 2],
            drawn: Instant::now(),
        }
    }
}

impl Screen {
    /// Blick weich zum Mauszeiger ziehen; `false`, sobald er angekommen ist.
    fn follow(&mut self, cursor: Option<POINT>, desk: &RECT, elapsed: f32) -> bool {
        let Some(cursor) = cursor else { return false };
        // Ein gestrecktes Bild muss sich auf allen Monitoren gleich bewegen.
        let rect = if self.current.as_ref().is_some_and(|c| c.span) { desk } else { &self.monitor.rect };
        let axis = |at: i32, from: i32, size: i32| ((at - from) as f32 / size as f32 * 2.0 - 1.0).clamp(-1.0, 1.0);
        let goal = [
            axis(cursor.x, rect.left, rect.right - rect.left),
            axis(cursor.y, rect.top, rect.bottom - rect.top),
        ];
        let pull = 1.0 - (-elapsed * 7.0).exp();
        let mut moving = false;
        for (look, goal) in self.look.iter_mut().zip(goal) {
            if (goal - *look).abs() > 0.002 {
                *look += (goal - *look) * pull;
                moving = true;
            }
        }
        moving
    }
}

/// Kleinstes Rechteck um alle Monitore.
fn desk(screens: &[Screen]) -> RECT {
    let rects = screens.iter().map(|s| s.monitor.rect);
    rects
        .reduce(|a, b| RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) })
        .unwrap_or_default()
}

/// Der Ausschnitt, den ein Monitor von einem gestreckten Bild zeigt.
fn part(desk: &RECT, own: &RECT) -> View {
    let size = [(desk.right - desk.left).max(1) as f32, (desk.bottom - desk.top).max(1) as f32];
    let part = [
        (own.left - desk.left) as f32 / size[0],
        (own.top - desk.top) as f32 / size[1],
        (own.right - own.left) as f32 / size[0],
        (own.bottom - own.top) as f32 / size[1],
    ];
    View { size, part }
}

/// Nächster Eintrag in Richtung `delta`, Wiederholungen übersprungen.
fn neighbour(items: &[Item], at: usize, delta: isize) -> usize {
    let count = items.len() as isize;
    (1..=count)
        .map(|n| (at as isize + n * delta).rem_euclid(count) as usize)
        .find(|&n| !items[n].repeat)
        .unwrap_or(at)
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some((window, surface)) = self.output.take() {
            drop(surface);
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// Wartet auf den Papierkorb, bis kein Video die Datei mehr offen hält.
struct Trash {
    path: PathBuf,
    poster: Option<PathBuf>,
    since: Instant,
    retry: Instant,
}

struct App {
    control: HWND,
    config: Config,
    state: State,
    gfx: Gfx,
    videos: Option<VideoFactory>,
    host: Option<Host>,
    screens: Vec<Screen>,
    loader: Loader,
    cache: HashMap<PathBuf, Weak<RefCell<Source>>>,
    warm: VecDeque<(PathBuf, Shared)>,
    loading: HashSet<PathBuf>,
    /// Schon übersetzte Effekte nach Name.
    effects: HashMap<String, Shared>,
    /// Zuletzt angeklicktes Online-Bild und Zielmonitor; nur dieses wird gesetzt.
    ordered: Option<(PathBuf, Option<usize>)>,
    trash: Vec<Trash>,
    /// Rand für Parallax; gleitet beim Umschalten, damit das Bild nicht springt.
    margin: f32,
    glow: Glow,
    /// Wie weit das Umgebungslicht eingeblendet ist, 0..1.
    light: f32,
    picker: Option<Picker>,
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    rebuild_at: Option<Instant>,
    next_poll: Instant,
    precise_timer: bool,
    watching_mouse: bool,
    last_tick: Instant,
    quit: bool,
}

pub fn run(command: &str) -> windows::core::Result<()> {
    let control = shell::controller()?;
    let gfx = Gfx::new()?;
    let videos = VideoFactory::new(&gfx)
        .map_err(|e| config::log(&format!("Videos nicht verfügbar: {e}")))
        .ok();
    let mut app = App {
        control,
        config: config::load(),
        state: config::load_state(),
        videos,
        host: None,
        screens: Vec::new(),
        loader: Loader::new(control),
        cache: HashMap::new(),
        warm: VecDeque::new(),
        loading: HashSet::new(),
        effects: HashMap::new(),
        ordered: None,
        trash: Vec::new(),
        margin: 0.0,
        glow: Glow::new(&gfx)?,
        light: 0.0,
        picker: None,
        d2d: unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? },
        write: unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? },
        gfx,
        rebuild_at: None,
        next_poll: Instant::now(),
        precise_timer: false,
        watching_mouse: false,
        last_tick: Instant::now(),
        quit: false,
    };
    app.apply_config();
    app.margin = app.margin_goal();
    app.light = app.state.ambient as u32 as f32;
    shell::add_tray(control);
    app.rebuild();
    if !command.is_empty() {
        app.command(command);
    } else if app.state.monitors.is_empty() {
        app.open_picker("");
    }
    app.main_loop();
    shell::remove_tray(control);
    Ok(())
}

impl App {
    fn main_loop(&mut self) {
        let mut message = MSG::default();
        while !self.quit {
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            while let Some(event) = win::pop() {
                self.handle(event);
            }
            self.receive();
            let timeout = self.tick();
            self.set_precise_timer(timeout < Duration::from_millis(50));
            unsafe {
                // Läuft schon eine Bewegung, bestimmt der Bildtakt; Mausmeldungen (bis 8000/s) wecken dann nicht.
                let wake_on = if timeout < Duration::from_millis(50) { QS_ALLINPUT & !QS_RAWINPUT } else { QS_ALLINPUT };
                // Aufrunden, sonst dreht die Schleife unter einer Millisekunde leer.
                let millis = timeout.as_micros().div_ceil(1000) as u32;
                MsgWaitForMultipleObjectsEx(None, millis, wake_on, MWMO_INPUTAVAILABLE);
            }
        }
    }

    fn set_precise_timer(&mut self, on: bool) {
        if on != self.precise_timer {
            self.precise_timer = on;
            unsafe {
                if on {
                    timeBeginPeriod(1);
                } else {
                    timeEndPeriod(1);
                }
            }
        }
    }

    fn apply_config(&mut self) {
        let c = &self.config;
        shell::register_hotkeys(
            self.control,
            &[
                (shell::HOTKEY_PICKER, &c.hotkey_picker),
                (shell::HOTKEY_NEXT, &c.hotkey_next),
                (shell::HOTKEY_PREV, &c.hotkey_prev),
                (shell::HOTKEY_RANDOM, &c.hotkey_random),
            ],
        );
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Command(command) => self.command(&command),
            Event::Hotkey(id) => self.command(match id {
                shell::HOTKEY_PICKER => "toggle",
                shell::HOTKEY_NEXT => "next",
                shell::HOTKEY_PREV => "prev",
                shell::HOTKEY_RANDOM => "random",
                _ => return,
            }),
            Event::TrayOpen => self.command("pick"),
            Event::TrayMenu => {
                let c = &self.config;
                let keys = [c.hotkey_picker.as_str(), &c.hotkey_next, &c.hotkey_prev, &c.hotkey_random];
                if let Some(command) = shell::tray_menu(self.control, keys, c.parallax_on(), self.state.span.is_some(), self.state.ambient) {
                    self.command(command);
                }
            }
            Event::DisplayChanged => self.rebuild_at = Some(Instant::now() + Duration::from_millis(1000)),
            Event::ExplorerRestarted => {
                shell::add_tray(self.control);
                self.rebuild_at = Some(Instant::now() + Duration::from_millis(1500));
            }
            event => {
                let Some(picker) = &mut self.picker else { return };
                match picker.handle(&event) {
                    Action::None => {
                        if matches!(event, Event::PickerPaint) {
                            if let Err(e) = picker.draw(&self.loader) {
                                config::log(&format!("Auswahl zeichnen: {e}"));
                            }
                        }
                    }
                    Action::Close => self.picker = None,
                    Action::ToggleParallax => self.command("parallax"),
                    Action::ToggleSpan => {
                        let at = picker.monitor;
                        self.toggle_span(at);
                    }
                    Action::ToggleAmbient => self.toggle_ambient(),
                    Action::ToggleAutostart => self.command("autostart"),
                    Action::Span(path) => {
                        self.picker = None;
                        self.state.ambient = false;
                        self.state.span = Some(path.clone());
                        self.set_wallpaper(&path, None);
                    }
                    Action::Effect(path, effect) => {
                        picker.set_effect(&path, effect.clone(), &self.loader);
                        self.set_effect(vec![path], effect);
                    }
                    Action::Delete(path, poster) => {
                        picker.remove(&path);
                        self.delete(path, poster);
                    }
                    Action::Download(path, remote, only_here) => {
                        self.ordered = Some((path.clone(), only_here.then_some(picker.monitor)));
                        self.loader.download(remote, path);
                    }
                    Action::Apply(path, only_here) => {
                        self.ordered = None;
                        let screen = only_here.then_some(picker.monitor);
                        self.picker = None;
                        self.set_wallpaper(&path, screen);
                        self.prefetch(&path);
                    }
                }
            }
        }
    }

    fn command(&mut self, command: &str) {
        match command {
            "next" => self.step(1),
            "prev" => self.step(-1),
            "random" => self.random(),
            "pick" => self.open_picker(""),
            "online" | "animated" => {
                self.picker = None;
                self.open_picker(if command == "online" { online::THEME } else { online::LIVE });
            }
            "toggle" => {
                if self.picker.take().is_none() {
                    self.open_picker("");
                }
            }
            "folder" => {
                if let Some(folder) = self.config.folders.first() {
                    shell::open(folder);
                }
            }
            "settings" => shell::open(&config::config_path()),
            "reload" => {
                self.config = config::load();
                self.apply_config();
                self.screens.iter_mut().for_each(|s| s.dirty = true);
            }
            "parallax" => {
                let on = !self.config.parallax_on();
                self.config.set_parallax(on);
                if let Some(picker) = &mut self.picker {
                    picker.parallax = on;
                    picker.redraw();
                }
            }
            "span" => self.toggle_span(0),
            "ambient" => self.toggle_ambient(),
            "autostart" => {
                shell::set_autostart(!shell::autostart_enabled());
                if let Some(picker) = &mut self.picker {
                    picker.autostart = shell::autostart_enabled();
                    picker.redraw();
                }
            }
            "quit" => self.quit = true,
            other => {
                if let Some(path) = other.strip_prefix("set ") {
                    let path = PathBuf::from(path);
                    if library::kind(&path).is_some() && path.exists() {
                        self.set_wallpaper(&path, None);
                    } else {
                        config::log(&format!("Keine unterstützte Datei: {}", path.display()));
                    }
                } else if let Some(name) = other.strip_prefix("effect ") {
                    let known = scene::EFFECTS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(n, _)| n.to_string());
                    if known.is_none() && name != "aus" {
                        config::log(&format!("Unbekannter Effekt: {name}"));
                    } else {
                        let shown = (0..self.screens.len()).filter_map(|n| self.chosen(n).cloned()).collect();
                        self.set_effect(shown, known);
                    }
                } else {
                    config::log(&format!("Unbekannter Befehl: {other}"));
                }
            }
        }
    }

    fn library(&self) -> Vec<Item> {
        let mut items = library::scan(&self.config.folders);
        items.retain(|i| !self.trash.iter().any(|t| t.path == i.path));
        items
    }

    fn margin_goal(&self) -> f32 {
        if self.config.parallax_on() { self.config.parallax.min(0.3) } else { 0.0 }
    }

    /// Strecken an: das Bild dieses Monitors über alle. Aus: jeder zeigt wieder sein eigenes.
    fn toggle_span(&mut self, screen: usize) {
        self.state.span = match self.state.span {
            Some(_) => None,
            None => self.chosen(screen).or(self.chosen(0)).cloned(),
        };
        // Beides zugleich geht nicht.
        self.state.ambient &= self.state.span.is_none();
        self.switched();
    }

    /// Umgebungslicht an: das Bild bleibt auf dem Hauptmonitor, die anderen leuchten mit. Aus: jeder zeigt wieder sein eigenes.
    fn toggle_ambient(&mut self) {
        self.state.ambient = !self.state.ambient;
        if let (true, Some(main)) = (self.state.ambient, self.screens.first()) {
            if let Some(path) = self.state.span.take() {
                self.state.monitors.insert(main.monitor.name.clone(), path);
            }
            if self.light == 0.0 {
                self.glow.reset();
            }
        }
        self.switched();
    }

    /// Nach dem Umschalten merken, in der Auswahl zeigen und die Monitore nachziehen.
    fn switched(&mut self) {
        config::save_state(&self.state);
        if let Some(picker) = &mut self.picker {
            picker.span = self.state.span.clone();
            picker.ambient = self.state.ambient;
            picker.redraw();
        }
        self.show();
    }

    /// Alle Monitore auf ihr gewähltes Bild bringen.
    fn show(&mut self) {
        let mut paths: Vec<PathBuf> = Vec::new();
        // Bei Umgebungslicht behalten die Nachbarn verdeckt, was sie hatten.
        let count = if self.state.ambient { 1.min(self.screens.len()) } else { self.screens.len() };
        for n in 0..count {
            let Some(path) = self.chosen(n).or(self.chosen(0)).cloned() else { continue };
            self.screens[n].wanted = Some(path.clone());
            self.screens[n].pending = None;
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        for path in paths {
            self.request(&path);
        }
    }

    /// Effekt für Bilder merken; wo sie gerade zu sehen sind, erscheint er sofort.
    fn set_effect(&mut self, paths: Vec<PathBuf>, effect: Option<String>) {
        for path in paths {
            match &effect {
                Some(name) => self.state.effects.insert(path, name.clone()),
                None => self.state.effects.remove(&path),
            };
        }
        config::save_state(&self.state);
        self.refresh_effects();
    }

    /// Jedem gezeigten Bild seinen Effekt zuordnen; noch nicht übersetzte werden bestellt.
    fn refresh_effects(&mut self) {
        for screen in &mut self.screens {
            for layer in [&mut screen.current, &mut screen.pending].into_iter().flatten() {
                let name = self.state.effects.get(&layer.path);
                layer.effect = name.and_then(|n| self.effects.get(n).cloned());
                if let (Some(name), None) = (name, &layer.effect) {
                    let path = scene::effect_path(name);
                    if self.loading.insert(path.clone()) {
                        self.loader.load(&path, Kind::Scene, 0);
                    }
                }
            }
            screen.dirty = true;
        }
    }

    /// Monitore mit diesem Bild bekommen das nächste, dann wandert es in den Papierkorb.
    fn delete(&mut self, path: PathBuf, poster: Option<PathBuf>) {
        let items = self.library();
        let gone = |p: &PathBuf| *p == path || Some(p) == poster.as_ref();
        let next = items.iter().position(|i| i.path == path).map(|at| neighbour(&items, at, 1));
        let next = next.map(|n| items[n].path.clone()).filter(|p| *p != path);
        if self.state.span.as_ref().is_some_and(gone) {
            self.state.span = next.clone();
            self.show();
        }
        for n in 0..self.screens.len() {
            if self.state.span.is_some() || !self.chosen(n).is_some_and(gone) {
                continue;
            }
            match &next {
                Some(next) => self.set_wallpaper(next, Some(n)),
                None => {
                    // Letztes Bild: wieder den Windows-Hintergrund zeigen.
                    let monitor = self.screens[n].monitor.clone();
                    self.state.monitors.remove(&monitor.name);
                    self.screens[n] = Screen::new(monitor);
                    config::save_state(&self.state);
                }
            }
        }
        if self.state.ambient {
            // Verdeckte Bilder der Nachbarn dürfen die Datei nicht festhalten.
            for screen in self.screens.iter_mut().skip(1) {
                if screen.current.as_ref().is_some_and(|c| gone(&c.path)) {
                    screen.current = None;
                }
                if screen.pending.as_ref().is_some_and(|c| gone(&c.path)) {
                    screen.pending = None;
                }
            }
        }
        self.state.monitors.retain(|_, p| !gone(p));
        self.state.effects.remove(&path);
        config::save_state(&self.state);
        self.warm.retain(|(p, _)| *p != path);
        let now = Instant::now();
        self.trash.push(Trash { path, poster, since: now, retry: now });
    }

    fn empty_trash(&mut self, now: Instant) {
        let cache = &self.cache;
        self.trash.retain_mut(|t| {
            if now < t.retry {
                return true;
            }
            t.retry = now + Duration::from_millis(200);
            let late = now > t.since + Duration::from_secs(6);
            if cache.get(&t.path).is_some_and(|s| s.strong_count() > 0) && !late {
                return true;
            }
            let paths: Vec<PathBuf> = [Some(t.path.clone()), t.poster.clone()].into_iter().flatten().collect();
            if shell::recycle(&paths) {
                return false;
            }
            if late {
                config::log(&format!("Löschen nicht möglich: {}", t.path.display()));
                win::message_box(&format!("Konnte nicht gelöscht werden:\n{}", t.path.display()));
            }
            !late
        });
    }

    /// Was auf einem Monitor gewählt ist.
    fn chosen(&self, screen: usize) -> Option<&PathBuf> {
        if self.state.span.is_some() {
            return self.state.span.as_ref();
        }
        let screen = if self.state.ambient { 0 } else { screen };
        self.screens.get(screen).and_then(|s| self.state.monitors.get(&s.monitor.name))
    }

    fn step(&mut self, delta: isize) {
        let items = self.library();
        if items.is_empty() {
            return;
        }
        let at = self.chosen(0).and_then(|p| items.iter().position(|i| i.is(p)));
        let next = at.map_or(0, |at| neighbour(&items, at, delta));
        let path = items[next].path.clone();
        self.set_wallpaper(&path, None);
        self.prefetch(&path);
    }

    fn random(&mut self) {
        let items = self.library();
        let current = self.chosen(0);
        let others: Vec<&Item> = items.iter().filter(|i| !i.repeat && !current.is_some_and(|c| i.is(c))).collect();
        if others.is_empty() {
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() / 100)
            .unwrap_or(0);
        let path = others[nanos as usize % others.len()].path.clone();
        self.set_wallpaper(&path, None);
    }

    /// Nachbarbilder vorab dekodieren, damit der nächste Wechsel sofort passiert.
    fn prefetch(&mut self, path: &Path) {
        let items = self.library();
        let Some(at) = items.iter().position(|i| i.path == path) else { return };
        for delta in [1, -1] {
            let item = &items[neighbour(&items, at, delta)];
            if item.kind == Kind::Still && self.lookup(&item.path).is_none() && self.loading.insert(item.path.clone()) {
                self.loader.load(&item.path, item.kind, self.max_side());
            }
        }
    }

    /// `start` ist das Theme, das zuerst gezeigt wird; leer = alle.
    fn open_picker(&mut self, start: &str) {
        if self.picker.is_some() {
            return;
        }
        let monitors: Vec<Monitor> = self.screens.iter().map(|s| s.monitor.clone()).collect();
        if monitors.is_empty() {
            return;
        }
        let index = win::monitor_under_cursor(&monitors);
        let current = self.chosen(index).cloned();
        let mut items = self.library();
        if let Some(folder) = self.config.folders.first() {
            items.extend(online::catalog(folder));
        }
        self.loader.forget_previews();
        match Picker::open(&self.d2d, &self.write, &monitors[index], index, items, current.as_ref(), start, self.config.parallax_on()) {
            Ok(mut picker) => {
                picker.effects = self.state.effects.clone();
                picker.span = self.state.span.clone();
                picker.ambient = self.state.ambient;
                picker.autostart = shell::autostart_enabled();
                picker.several = monitors.len() > 1;
                picker.redraw();
                self.picker = Some(picker);
            }
            Err(e) => config::log(&format!("Auswahl öffnen: {e}")),
        }
    }

    fn set_wallpaper(&mut self, path: &Path, only: Option<usize>) {
        // Gestreckt gibt es kein Bild für nur einen Monitor.
        let only = if self.state.span.is_some() { None } else { only };
        // Bei Umgebungslicht zeigt nur der Hauptmonitor ein Bild.
        let only = if self.state.ambient { Some(0) } else { only };
        if self.state.span.is_some() {
            self.state.span = Some(path.to_path_buf());
        }
        for (i, screen) in self.screens.iter_mut().enumerate() {
            if only.is_none_or(|o| o == i) {
                screen.wanted = Some(path.to_path_buf());
                screen.pending = None;
                let own = self.state.monitors.entry(screen.monitor.name.clone());
                if self.state.span.is_some() {
                    // Die einzelnen Bilder kommen nach dem Ausschalten wieder.
                    own.or_insert_with(|| path.to_path_buf());
                } else {
                    *own.or_default() = path.to_path_buf();
                }
            }
        }
        config::save_state(&self.state);
        self.request(path);
    }

    fn lookup(&self, path: &Path) -> Option<Shared> {
        self.cache.get(path).and_then(Weak::upgrade)
    }

    fn max_side(&self) -> u32 {
        let longest = self.screens.iter().map(|s| s.monitor.width().max(s.monitor.height())).max().unwrap_or(0);
        // Auch gestreckt soll es scharf bleiben; mehr als 16384 kann keine Textur.
        let desk = desk(&self.screens);
        let wide = (desk.right - desk.left).max(desk.bottom - desk.top);
        (longest.max(wide).max(0) as u32).clamp(3840, 16384)
    }

    fn request(&mut self, path: &Path) {
        if let Some(source) = self.lookup(path) {
            self.assign(path, source);
            return;
        }
        let Some(kind) = library::kind(path) else { return };
        if kind == Kind::Video {
            let Some(videos) = &self.videos else { return };
            match videos.open(path) {
                Ok(video) => {
                    let source = Rc::new(RefCell::new(Source::Video(video)));
                    self.cache.insert(path.to_path_buf(), Rc::downgrade(&source));
                    self.assign(path, source);
                }
                Err(e) => config::log(&format!("Video {}: {e}", path.display())),
            }
        } else if self.loading.insert(path.to_path_buf()) {
            self.loader.load(path, kind, self.max_side());
        }
    }

    fn assign(&mut self, path: &Path, source: Shared) {
        let span = self.state.span.as_deref() == Some(path);
        for screen in &mut self.screens {
            if screen.wanted.as_deref() == Some(path) {
                screen.wanted = None;
                let same = screen.current.as_ref().is_some_and(|c| Rc::ptr_eq(&c.source, &source) && c.span == span);
                if let (true, Some(current)) = (same, &mut screen.current) {
                    current.path = path.to_path_buf();
                }
                screen.pending = (!same).then(|| Layer { path: path.to_path_buf(), source: source.clone(), effect: None, span });
            }
        }
        self.refresh_effects();
    }

    fn receive(&mut self) {
        while let Ok(result) = self.loader.results.try_recv() {
            match result {
                Loaded::Thumb(path, frame, size) => {
                    if let Some(picker) = &mut self.picker {
                        if let Some(size) = size {
                            picker.sizes.insert(path.clone(), size);
                        }
                        match frame {
                            Some(frame) => picker.add_thumbnail(path, frame),
                            None => picker.thumbnail_missing(path),
                        }
                    }
                }
                Loaded::Download(path, result) => {
                    if let Err(e) = &result {
                        config::log(&format!("Laden von {}: {e}", path.display()));
                    }
                    if let Some(picker) = &mut self.picker {
                        picker.downloaded(path.clone(), result.is_ok());
                    }
                    if self.ordered.as_ref().is_some_and(|(p, _)| p == &path) {
                        let (path, screen) = self.ordered.take().unwrap();
                        if result.is_ok() {
                            self.set_wallpaper(&path, screen);
                        }
                    }
                }
                Loaded::Scene(path, code) => {
                    self.loading.remove(&path);
                    let scene = code.and_then(|c| Scene::new(&self.gfx, &c, self.config.scene_fps).map_err(|e| e.to_string()));
                    match scene {
                        Ok(scene) if path.extension().is_some_and(|e| e == "effekt") => {
                            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                            self.effects.insert(name, Rc::new(RefCell::new(Source::Scene(scene))));
                            self.refresh_effects();
                        }
                        Ok(scene) => {
                            let source = Rc::new(RefCell::new(Source::Scene(scene)));
                            self.cache.insert(path.clone(), Rc::downgrade(&source));
                            self.assign(&path, source);
                        }
                        Err(e) => config::log(&format!("Szene {}: {e}", path.display())),
                    }
                }
                Loaded::Media(path, Err(e)) => {
                    self.loading.remove(&path);
                    config::log(&format!("{}: {e}", path.display()));
                }
                Loaded::Media(path, Ok(frames)) => {
                    self.loading.remove(&path);
                    match Source::from_frames(&self.gfx, frames, library::kind(&path).unwrap_or(Kind::Still)) {
                        Ok(source) => {
                            let still = matches!(source, Source::Still(_));
                            let source = Rc::new(RefCell::new(source));
                            self.cache.insert(path.clone(), Rc::downgrade(&source));
                            if still {
                                self.warm.retain(|(p, _)| p != &path);
                                self.warm.push_back((path.clone(), source.clone()));
                                while self.warm.len() > WARM_STILLS {
                                    self.warm.pop_front();
                                }
                            }
                            self.assign(&path, source);
                        }
                        Err(e) => config::log(&format!("Textur für {}: {e}", path.display())),
                    }
                }
            }
        }
        self.cache.retain(|_, w| w.strong_count() > 0);
    }

    /// Fenster für alle Monitore neu aufbauen (Start, Monitorwechsel, Explorer-Neustart).
    fn rebuild(&mut self) {
        self.picker = None;
        self.screens.clear();
        self.host = Host::find();
        self.screens = win::monitors().into_iter().map(Screen::new).collect();
        let items = self.library();
        let span = self.state.span.clone().filter(|p| p.exists());
        if span.is_none() && self.state.span.take().is_some() {
            config::log("Gestrecktes Bild fehlt, zeige wieder die einzelnen");
        }
        let primary = self.screens.first().and_then(|s| self.state.monitors.get(&s.monitor.name)).cloned();
        let mut paths = Vec::new();
        for screen in &mut self.screens {
            // Unbekannte Monitore bekommen das Bild des Hauptmonitors.
            let path = span.as_ref().or(self.state.monitors.get(&screen.monitor.name)).or(primary.as_ref());
            if let Some(path) = path.filter(|p| p.exists()).cloned().or_else(|| {
                primary.as_ref()?;
                items.first().map(|i| i.path.clone())
            }) {
                screen.wanted = Some(path.clone());
                paths.push(path);
            }
        }
        for path in paths {
            self.request(&path);
        }
    }

    fn poll(&mut self) {
        if self.host.as_ref().is_none_or(|h| !h.alive()) && self.rebuild_at.is_none() {
            self.rebuild_at = Some(Instant::now() + Duration::from_secs(2));
        }
        if self.config.pause_when_covered {
            let monitors: Vec<Monitor> = self.screens.iter().map(|s| s.monitor.clone()).collect();
            for (screen, covered) in self.screens.iter_mut().zip(desktop::covered(&monitors)) {
                if screen.covered && !covered {
                    screen.dirty = true;
                }
                screen.covered = covered;
            }
        } else {
            self.screens.iter_mut().for_each(|s| s.covered = false);
        }
        let watch = self.config.parallax_on() && self.screens.iter().any(|s| s.output.is_some() && !s.covered);
        if watch != self.watching_mouse {
            self.watching_mouse = watch;
            win::watch_mouse(self.control, watch);
        }
    }

    /// Einen Durchlauf rendern; liefert, wie lange geschlafen werden darf.
    fn tick(&mut self) -> Duration {
        let now = Instant::now();
        if self.rebuild_at.is_some_and(|t| now >= t) {
            self.rebuild_at = None;
            self.rebuild();
        }
        if now >= self.next_poll {
            self.next_poll = now + POLL;
            self.poll();
        }

        self.empty_trash(now);

        // Jede Quelle nur einmal aktualisieren, auch wenn mehrere Monitore sie zeigen.
        let mut sources: Vec<(Shared, bool)> = Vec::new();
        for (n, screen) in self.screens.iter().enumerate() {
            // Ganz vom Umgebungslicht verdeckt: nichts abspielen.
            let hidden = n > 0 && self.light >= 1.0;
            let layers = [(&screen.current, !screen.covered && !hidden), (&screen.previous, true), (&screen.pending, true)];
            for (layer, visible) in layers {
                let Some(layer) = layer else { continue };
                for source in [Some(&layer.source), layer.effect.as_ref()].into_iter().flatten() {
                    match sources.iter_mut().find(|(s, _)| Rc::ptr_eq(s, source)) {
                        Some((_, v)) => *v |= visible,
                        None => sources.push((source.clone(), visible)),
                    }
                }
            }
        }
        let mut wake = self.next_poll;
        for (source, visible) in &sources {
            let mut s = source.borrow_mut();
            s.set_paused(!visible);
            if s.update(&self.gfx, now) {
                for screen in &mut self.screens {
                    if screen.current.as_ref().is_some_and(|c| [Some(&c.source), c.effect.as_ref()].into_iter().flatten().any(|s| Rc::ptr_eq(s, source))) {
                        screen.dirty = true;
                    }
                }
            }
            if *visible || !s.ready() {
                if let Some(next) = s.next_wake(now) {
                    wake = wake.min(next);
                }
            }
        }

        if let Some(picker) = &mut self.picker {
            if picker.animate(now) {
                wake = wake.min(now + FRAME);
            }
        }

        let elapsed = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        let goal = self.margin_goal();
        if self.margin != goal {
            self.margin += (goal - self.margin) * (1.0 - (-elapsed * 9.0).exp());
            if (goal - self.margin).abs() < 0.0003 {
                self.margin = goal;
            }
            self.screens.iter_mut().for_each(|s| s.dirty = true);
            wake = wake.min(now + FRAME);
        }
        let margin = self.margin;
        let ambient = self.state.ambient as u32 as f32;
        if self.light != ambient {
            self.light = if self.light < ambient { (self.light + elapsed * 2.5).min(1.0) } else { (self.light - elapsed * 2.5).max(0.0) };
            self.screens.iter_mut().skip(1).for_each(|s| s.dirty = true);
            wake = wake.min(now + FRAME);
        }
        let cursor = if goal > 0.0 { win::cursor() } else { None };

        let duration = match self.config.transition.as_str() {
            "none" => Duration::ZERO,
            _ => Duration::from_millis(self.config.transition_ms),
        };
        let mode = match self.config.transition.as_str() {
            "fade" => 1.0,
            "wipe" => 2.0,
            _ => 3.0,
        };

        let desk = desk(&self.screens);
        let main = self.screens.first().map(|s| s.monitor.rect).unwrap_or_default();
        let several = self.screens.len() > 1;
        let (mut light, mut lit) = (0.0, false);
        for (n, screen) in self.screens.iter_mut().enumerate() {
            // Der Hauptmonitor steht vorn und ist hier schon gezeichnet.
            if n == 1 && self.light > 0.0 {
                let (changed, next) = self.glow.step(&self.gfx, now);
                lit = changed;
                if let Some(next) = next {
                    wake = wake.min(next);
                }
                if self.glow.ready() {
                    light = self.light;
                }
            }
            screen.dirty |= n > 0 && light > 0.0 && lit;
            // Neues Bild übernehmen, sobald es wirklich bereit ist.
            if screen.pending.as_ref().is_some_and(|p| p.source.borrow().failed()) {
                config::log("Video lässt sich nicht abspielen (Codec fehlt?)");
                screen.pending = None;
            }
            if screen.pending.as_ref().is_some_and(|p| p.source.borrow().ready()) {
                screen.previous = screen.current.take();
                screen.current = screen.pending.take();
                screen.started = now;
                screen.switching = true;
                screen.dirty = true;
            }
            let current = screen.current.clone();
            // Nachbarn erst zeigen, wenn dessen Farben da sind.
            if (current.is_none() && light == 0.0) || (n > 0 && self.light >= 1.0 && light == 0.0) {
                continue;
            }
            if screen.output.is_none() {
                let Some(host) = &self.host else { continue };
                let (width, height) = (screen.monitor.width() as u32, screen.monitor.height() as u32);
                let output = host.create_window(&screen.monitor).and_then(|window| {
                    self.gfx.surface(window, width, height).map(|surface| (window, surface))
                });
                match output {
                    Ok(output) => screen.output = Some(output),
                    Err(e) => {
                        config::log(&format!("Fenster für {}: {e}", screen.monitor.name));
                        screen.current = None;
                        continue;
                    }
                }
            }
            let moving = !screen.covered && light < 1.0 && screen.follow(cursor, &desk, elapsed);
            // Eingeschaltet, während ein Fenster den Hauptmonitor verdeckt: einmal trotzdem zeichnen.
            let wanted = n == 0 && several && self.light > 0.0 && !self.glow.captured();
            if !screen.switching && !wanted && (!screen.dirty || screen.covered) {
                if !moving {
                    continue;
                }
                // Schnelle Mäuse melden sich 1000-mal pro Sekunde, gezeichnet wird im Bildtakt.
                if now < screen.drawn + FRAME {
                    wake = wake.min(screen.drawn + FRAME);
                    continue;
                }
            }
            if moving {
                wake = wake.min(now + FRAME);
            }
            screen.drawn = now;
            let Some((_, surface)) = &screen.output else { continue };
            let progress = if !screen.switching || duration.is_zero() {
                1.0
            } else {
                (now - screen.started).as_secs_f32() / duration.as_secs_f32()
            }
            .min(1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);

            let spanned = part(&desk, &screen.monitor.rect);
            self.gfx.begin(surface);
            if progress < 1.0 && light < 1.0 {
                if let Some(previous) = &screen.previous {
                    previous.draw(&self.gfx, surface, &spanned, (0.0, 1.0), margin, screen.look);
                }
            }
            let mode = if progress < 1.0 { mode } else { 0.0 };
            if let Some(current) = current.filter(|_| light < 1.0) {
                current.draw(&self.gfx, surface, &spanned, (mode, eased), margin, screen.look);
            }
            if light > 0.0 {
                self.glow.draw(&self.gfx, &main, &screen.monitor.rect, light * light * (3.0 - 2.0 * light));
            }
            if n == 0 && several && self.light > 0.0 {
                if let Err(e) = self.glow.capture(&self.gfx, surface, now) {
                    config::log(&format!("Umgebungslicht: {e}"));
                }
            }
            if let Err(e) = self.gfx.present(surface) {
                config::log(&format!("Darstellung: {e}"));
                self.rebuild_at = Some(now + Duration::from_secs(2));
            }
            screen.dirty = false;
            if progress >= 1.0 {
                screen.switching = false;
                screen.previous = None;
            } else {
                wake = wake.min(now + FRAME);
            }
        }

        if let Some(at) = self.trash.iter().map(|t| t.retry).min() {
            wake = wake.min(at);
        }
        if let Some(at) = self.rebuild_at {
            wake = wake.min(at);
        }
        wake.saturating_duration_since(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_spanned_picture() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let desk = rect(-1080, -1440, 3440, 1440);
        let view = part(&desk, &rect(0, 0, 3440, 1440));
        assert_eq!(view.size, [4520.0, 2880.0]);
        assert_eq!(view.part, [1080.0 / 4520.0, 0.5, 3440.0 / 4520.0, 0.5]);
        assert_eq!(part(&desk, &desk).part, [0.0, 0.0, 1.0, 1.0]);
    }
}
