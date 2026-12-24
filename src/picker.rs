//! Auswahl wie in Omarchy: schräge Streifen direkt über dem Desktop, die Mitte aufgeklappt.
//! Maße und Farben stammen aus Omarchys `ImagePicker.qml` und den `colors.toml` der Themes.
use crate::library::{Item, Kind};
use crate::loader::{Frame, Loader};
use crate::online::Remote;
use crate::scene;
use crate::win::{self, Event, Monitor};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmEnableBlurBehindWindow, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("omawall.picker");

const EXPANDED: (f32, f32) = (768.0, 475.0);
const SLICE: (f32, f32) = (108.0, 432.0);
const SPACING: f32 = -30.0;
const SKEW: f32 = 28.0;
/// Streifen je Seite, höchstens.
const MAX_RADIUS: isize = 16;
/// Spätestens dann erscheint die Auswahl, auch wenn Vorschaubilder fehlen.
const REVEAL: Duration = Duration::from_millis(400);

/// Akzent, Hintergrund, Schrift je Omarchy-Theme.
const PALETTES: [(&str, [u32; 3]); 24] = [
    ("afterglow", [0xfaa968, 0x05182e, 0xf6dcac]),
    ("anduril-bluechip", [0x3d7bff, 0x0a0b0c, 0xd6d4cd]),
    ("catppuccin", [0x89b4fa, 0x1e1e2e, 0xcdd6f4]),
    ("catppuccin-latte", [0x1e66f5, 0xeff1f5, 0x4c4f69]),
    ("ethereal", [0x7d82d9, 0x060b1e, 0xffcead]),
    ("everforest", [0x7fbbb3, 0x2d353b, 0xd3c6aa]),
    ("flexoki-light", [0x205ea6, 0xfffcf0, 0x100f0f]),
    ("gruvbox", [0x7daea3, 0x282828, 0xd4be98]),
    ("hackerman", [0x82fb9c, 0x0b0c16, 0xddf7ff]),
    ("jade-horse", [0x8bcbb1, 0x142620, 0xdfede5]),
    ("kanagawa", [0xdcd7ba, 0x1f1f28, 0xdcd7ba]),
    ("last-horizon", [0xb59790, 0x0c0b0c, 0xfafcfb]),
    ("lumon", [0x8bc9eb, 0x16242d, 0xd6e2ee]),
    ("lupine", [0x3264eb, 0xfafafa, 0x212121]),
    ("matte-black", [0xe68e0d, 0x121212, 0xbebebe]),
    ("miasma", [0x78824b, 0x222222, 0xc2c2b0]),
    ("nord", [0x81a1c1, 0x2e3440, 0xd8dee9]),
    ("ristretto", [0xf38d70, 0x2c2525, 0xe6d9db]),
    ("rose-pine", [0x56949f, 0xfaf4ed, 0x575279]),
    ("solitude", [0x798186, 0x101315, 0xcacccc]),
    ("starship", [0xff9f0a, 0x1c1c1e, 0xf5f5f7]),
    ("tokyo-night", [0x7aa2f7, 0x1a1b26, 0xa9b1d6]),
    ("vantablack", [0x8d8d8d, 0x000000, 0xffffff]),
    ("white", [0x6e6e6e, 0xffffff, 0x000000]),
];

fn palette(theme: &str) -> [u32; 3] {
    let found = PALETTES.iter().find(|(name, _)| name.eq_ignore_ascii_case(theme));
    found.map_or([0x7aa2f7, 0x1a1b26, 0xa9b1d6], |p| p.1)
}

/// Schild und Farbe je Art; das Wort findet auch die Suche.
fn badge(kind: Kind) -> (&'static str, u32) {
    match kind {
        Kind::Still => ("Bild", 0x7aa2f7),
        Kind::Gif => ("GIF", 0xe0af68),
        Kind::Video => ("Video", 0xff8f6b),
        Kind::Layers => ("Parallax", 0x9ece6a),
        Kind::Scene => ("Szene", 0xc79bff),
    }
}

/// Filterleiste über der Auswahl: Name und was darunter fällt.
const GROUPS: [(&str, u32, fn(Kind) -> bool); 4] = [
    ("Alle", 0, |_| true),
    ("Bilder", 0x7aa2f7, |k| matches!(k, Kind::Still | Kind::Layers)),
    ("Videos", 0xff8f6b, |k| matches!(k, Kind::Video | Kind::Gif)),
    ("Szenen", 0xc79bff, |k| k == Kind::Scene),
];

/// `3-swirl-buck` → `3 Swirl Buck`
fn label(name: &str) -> String {
    let words = name.split(['-', '_', ' ']).filter(|w| !w.is_empty());
    let words = words.map(|w| {
        let mut chars = w.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    });
    words.collect::<Vec<_>>().join(" ")
}

pub enum Action {
    None,
    Close,
    /// Pfad und ob nur dieser Monitor gemeint ist.
    Apply(PathBuf, bool),
    /// Erst laden, dann setzen; die Auswahl bleibt offen.
    Download(PathBuf, Remote, bool),
    /// Bild samt Vorschaubild in den Papierkorb.
    Delete(PathBuf, Option<PathBuf>),
    ToggleParallax,
    ToggleSpan,
    ToggleAmbient,
    ToggleAutostart,
    /// Dieses Bild über alle Monitore strecken.
    Span(PathBuf),
    /// Effekt über diesem Bild, `None` = keiner.
    Effect(PathBuf, Option<String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Download {
    Running,
    Done,
    Failed,
}

pub struct Picker {
    pub window: HWND,
    pub monitor: usize,
    scale: f32,
    width: f32,
    height: f32,
    target: ID2D1HwndRenderTarget,
    title: IDWriteTextFormat,
    small: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    items: Vec<Item>,
    themes: Vec<String>,
    theme: usize,
    filter: String,
    /// Gewählter Eintrag in `GROUPS`, wie viele es je Eintrag gibt und wo er steht.
    group: usize,
    counts: [usize; GROUPS.len()],
    chips: [D2D_RECT_F; GROUPS.len()],
    visible: Vec<usize>,
    selected: usize,
    /// Läuft `selected` weich hinterher; daraus ergeben sich alle Streifen.
    position: f32,
    stepped: Instant,
    opened: Instant,
    revealed: bool,
    thumbs: HashMap<PathBuf, ID2D1Bitmap>,
    requested: HashSet<PathBuf>,
    /// Vorschau nicht erreichbar.
    missing: HashSet<PathBuf>,
    downloads: HashMap<PathBuf, Download>,
    /// Auflösung der Originale, soweit bekannt.
    pub sizes: HashMap<PathBuf, (u32, u32)>,
    /// Effekt je Bild.
    pub effects: BTreeMap<PathBuf, String>,
    hits: Vec<(D2D_RECT_F, usize)>,
    pub parallax: bool,
    switch: D2D_RECT_F,
    /// Über alle Monitore gestrecktes Bild.
    pub span: Option<PathBuf>,
    /// Gibt es überhaupt mehrere Monitore?
    pub several: bool,
    span_switch: D2D_RECT_F,
    /// Nachbarmonitore greifen die Farben des Hauptmonitors auf.
    pub ambient: bool,
    ambient_switch: D2D_RECT_F,
    /// Startet omawall mit Windows?
    pub autostart: bool,
    autostart_switch: D2D_RECT_F,
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |shift: u32| (rgb >> shift & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: channel(16), g: channel(8), b: channel(0), a }
}

fn inside(area: &D2D_RECT_F, x: i32, y: i32) -> bool {
    let (x, y) = (x as f32, y as f32);
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

fn rect(left: f32, top: f32, width: f32, height: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right: left + width, bottom: top + height }
}

impl Picker {
    pub fn open(
        factory: &ID2D1Factory,
        write: &IDWriteFactory,
        monitor: &Monitor,
        index: usize,
        items: Vec<Item>,
        current: Option<&PathBuf>,
        start: &str,
        parallax: bool,
    ) -> Result<Picker> {
        win::register_class(CLASS, Some(window_proc));
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("omawall Auswahl"),
                WS_POPUP,
                monitor.rect.left,
                monitor.rect.top,
                monitor.width(),
                monitor.height(),
                None,
                None,
                win::instance(),
                None,
            )?;
            // Leere Unschärfe-Region: DWM übernimmt den Alphakanal, der Desktop bleibt sichtbar.
            let region = CreateRectRgn(0, 0, -1, -1);
            let blur = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: true.into(),
                hRgnBlur: region,
                ..Default::default()
            };
            let transparent = DwmEnableBlurBehindWindow(window, &blur);
            let _ = DeleteObject(region);
            transparent?;

            let size = D2D_SIZE_U { width: monitor.width() as u32, height: monitor.height() as u32 };
            let target = factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: window, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY },
            )?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            // Omarchys Schrift, falls installiert.
            let mut fonts = None;
            write.GetSystemFontCollection(&mut fonts, false)?;
            let (mut at, mut found) = (0, BOOL(0));
            if let Some(fonts) = &fonts {
                fonts.FindFamilyName(w!("JetBrainsMono Nerd Font"), &mut at, &mut found)?;
            }
            let family = if found.as_bool() { w!("JetBrainsMono Nerd Font") } else { w!("Cascadia Mono") };
            let format = |size: f32, weight| -> Result<IDWriteTextFormat> {
                let format = write.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * monitor.scale,
                    w!("de-de"),
                )?;
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(format)
            };

            let mut themes = vec![String::new()];
            for item in &items {
                if !item.theme.is_empty() && !themes.contains(&item.theme) {
                    themes.push(item.theme.clone());
                }
            }
            let mut picker = Picker {
                window,
                monitor: index,
                scale: monitor.scale,
                width: monitor.width() as f32,
                height: monitor.height() as f32,
                target,
                title: format(24.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                small: format(14.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                tiny: {
                    let tiny = format(10.5, DWRITE_FONT_WEIGHT_BOLD)?;
                    tiny.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                    tiny
                },
                items,
                themes,
                theme: 0,
                filter: String::new(),
                group: 0,
                counts: [0; GROUPS.len()],
                chips: [D2D_RECT_F::default(); GROUPS.len()],
                visible: Vec::new(),
                selected: 0,
                position: 0.0,
                stepped: Instant::now(),
                opened: Instant::now(),
                revealed: false,
                thumbs: HashMap::new(),
                requested: HashSet::new(),
                missing: HashSet::new(),
                downloads: HashMap::new(),
                sizes: HashMap::new(),
                effects: BTreeMap::new(),
                hits: Vec::new(),
                parallax,
                switch: D2D_RECT_F::default(),
                span: None,
                several: false,
                span_switch: D2D_RECT_F::default(),
                ambient: false,
                ambient_switch: D2D_RECT_F::default(),
                autostart: false,
                autostart_switch: D2D_RECT_F::default(),
            };
            picker.theme = picker.themes.iter().position(|t| t == start).unwrap_or(0);
            picker.refilter(current);
            let _ = ShowWindow(window, SW_SHOW);
            let _ = SetForegroundWindow(window);
            let _ = SetFocus(window);
            Ok(picker)
        }
    }

    fn refilter(&mut self, keep: Option<&PathBuf>) {
        let theme = &self.themes[self.theme];
        let needle = self.filter.to_lowercase();
        let found: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| if theme.is_empty() { !i.repeat && i.remote.is_none() } else { &i.theme == theme })
            .filter(|(_, i)| {
                let category = i.remote.as_ref().map_or("", |r| r.category());
                [&i.name, &label(&i.name), &i.theme, category, badge(i.kind).0].iter().any(|text| text.to_lowercase().contains(&needle))
            })
            .map(|(n, _)| n)
            .collect();
        self.counts = GROUPS.map(|(_, _, fits)| found.iter().filter(|&&n| fits(self.items[n].kind)).count());
        let fits = GROUPS[self.group].2;
        self.visible = found.into_iter().filter(|&n| fits(self.items[n].kind)).collect();
        self.selected = keep
            .and_then(|path| self.visible.iter().position(|&n| self.items[n].is(path)))
            .unwrap_or(0);
        self.position = self.selected as f32;
    }

    /// Nur noch Bilder, Videos oder Szenen zeigen.
    fn show_group(&mut self, group: usize) {
        let keep = self.selected_path();
        self.group = group;
        self.refilter(keep.as_ref());
    }

    fn step(&mut self, delta: isize) {
        let count = self.visible.len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        }
    }

    /// Einen Schritt weiter gleiten; `true`, solange noch Bewegung ist.
    pub fn animate(&mut self, now: Instant) -> bool {
        let elapsed = (now - self.stepped).as_secs_f32().min(0.05);
        self.stepped = now;
        if !self.revealed {
            let (from, to) = self.window();
            let ready = (from..to).all(|n| self.thumbs.contains_key(&self.items[self.visible[n]].path));
            if ready || now >= self.opened + REVEAL {
                self.revealed = true;
                self.redraw();
            }
            return !self.revealed;
        }
        let goal = self.selected as f32;
        if self.position == goal {
            return false;
        }
        // Weite Sprünge nicht durch die ganze Sammlung fahren.
        self.position = self.position.clamp(goal - 6.0, goal + 6.0);
        self.position += (goal - self.position) * (1.0 - (-elapsed * 16.0).exp());
        if (goal - self.position).abs() < 0.002 {
            self.position = goal;
        }
        self.redraw();
        true
    }

    /// Streifen je Seite, die auf den Monitor passen.
    fn radius(&self) -> isize {
        let free = self.width / self.scale - EXPANDED.0;
        ((free / (2.0 * (SLICE.0 + SPACING))).ceil() as isize + 1).clamp(1, MAX_RADIUS)
    }

    /// Bereich der gezeigten Einträge.
    fn window(&self) -> (usize, usize) {
        let (center, radius) = (self.position.round() as isize, self.radius());
        let count = self.visible.len() as isize;
        ((center - radius).clamp(0, count) as usize, (center + radius + 1).clamp(0, count) as usize)
    }

    fn selected_path(&self) -> Option<PathBuf> {
        self.visible.get(self.selected).map(|&n| self.items[n].path.clone())
    }

    pub fn handle(&mut self, event: &Event) -> Action {
        let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) < 0 };
        match *event {
            Event::PickerKey(key) => match VIRTUAL_KEY(key) {
                VK_ESCAPE if self.filter.is_empty() => return Action::Close,
                VK_ESCAPE => {
                    let keep = self.selected_path();
                    self.filter.clear();
                    self.refilter(keep.as_ref());
                }
                VK_LEFT | VK_UP => self.step(-1),
                VK_RIGHT | VK_DOWN => self.step(1),
                VK_PRIOR => self.step(-5),
                VK_NEXT => self.step(5),
                VK_HOME => self.selected = 0,
                VK_END => self.selected = self.visible.len().saturating_sub(1),
                VK_TAB => {
                    // Themes, in denen der Filter nichts übrig lässt, überspringen.
                    let count = self.themes.len();
                    for _ in 0..count {
                        self.theme = (self.theme + if held(VK_SHIFT) { count - 1 } else { 1 }) % count;
                        self.refilter(None);
                        if !self.visible.is_empty() {
                            break;
                        }
                    }
                }
                VIRTUAL_KEY(n @ 0x31..=0x34) if held(VK_CONTROL) => self.show_group((n - 0x31) as usize),
                VK_RETURN => {
                    return self.choose(held(VK_SHIFT));
                }
                VK_BACK => {
                    self.filter.pop();
                    self.refilter(None);
                }
                _ => return Action::None,
            },
            Event::PickerChar(c) => {
                if c.is_control() {
                    return Action::None;
                }
                self.filter.push(c);
                self.refilter(None);
            }
            Event::PickerWheel(delta) => self.step(if delta > 0 { -1 } else { 1 }),
            Event::PickerClick(x, y) => {
                if inside(&self.switch, x, y) {
                    return Action::ToggleParallax;
                }
                if inside(&self.span_switch, x, y) {
                    return Action::ToggleSpan;
                }
                if inside(&self.ambient_switch, x, y) {
                    return Action::ToggleAmbient;
                }
                if inside(&self.autostart_switch, x, y) {
                    return Action::ToggleAutostart;
                }
                if let Some(group) = self.chips.iter().position(|chip| inside(chip, x, y)) {
                    self.show_group(group);
                    self.redraw();
                    return Action::None;
                }
                match self.hit(x, y) {
                    Some(i) if i == self.selected => {
                        return self.choose(held(VK_SHIFT));
                    }
                    Some(i) => self.selected = i,
                    None => return Action::Close,
                }
            }
            Event::PickerMenu(x, y) => return self.menu(x, y),
            // Nur zeichnen lassen – nicht erneut invalidieren, sonst Endlosschleife.
            Event::PickerPaint => return Action::None,
            Event::PickerDeactivated => return Action::Close,
            _ => return Action::None,
        }
        self.redraw();
        Action::None
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.hits.iter().rev().find(|(r, _)| inside(r, x, y)).map(|&(_, i)| i)
    }

    /// Rechtsklick-Menü für das Bild unter der Maus.
    fn menu(&mut self, x: i32, y: i32) -> Action {
        const DELETE: usize = 1;
        const PARALLAX: usize = 2;
        const SPAN: usize = 3;
        /// Ohne Effekt; danach folgen die Effekte der Reihe nach.
        const EFFECT: usize = 100;
        let item = self.hit(x, y).map(|n| &self.items[self.visible[n]]);
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return Action::None };
            if let Some(item) = item {
                // `&` würde Windows als Tastenkürzel verschlucken.
                let title = label(&item.name).replace('&', "&&");
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(title));
                if item.remote.is_none() || self.downloads.get(&item.path) == Some(&Download::Done) {
                    if let Ok(list) = CreatePopupMenu() {
                        let active = self.effects.get(&item.path);
                        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
                        let _ = AppendMenuW(list, check(active.is_none()), EFFECT, w!("Keiner"));
                        let _ = AppendMenuW(list, MF_SEPARATOR, 0, PCWSTR::null());
                        for (n, (name, _)) in scene::EFFECTS.iter().enumerate() {
                            let on = active.is_some_and(|a| a == name);
                            let _ = AppendMenuW(list, check(on), EFFECT + 1 + n, &HSTRING::from(*name));
                        }
                        let _ = AppendMenuW(menu, MF_POPUP, list.0 as usize, w!("Effekt"));
                    }
                    if self.several {
                        let on = if self.span.as_ref() == Some(&item.path) { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = AppendMenuW(menu, MF_STRING | on, SPAN, w!("Über alle Monitore strecken"));
                    }
                    let _ = AppendMenuW(menu, MF_STRING, DELETE, w!("Löschen (Papierkorb)"));
                }
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let checked = if self.parallax { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, MF_STRING | checked, PARALLAX, w!("Parallax-Effekt"));
            let mut point = POINT { x, y };
            let _ = ClientToScreen(self.window, &mut point);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, self.window, None);
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        match (chosen, item) {
            (DELETE, Some(item)) => Action::Delete(item.path.clone(), item.poster.clone()),
            (PARALLAX, _) => Action::ToggleParallax,
            (SPAN, Some(item)) if self.span.as_ref() == Some(&item.path) => Action::ToggleSpan,
            (SPAN, Some(item)) => Action::Span(item.path.clone()),
            (EFFECT.., Some(item)) => {
                let effect = (chosen - EFFECT).checked_sub(1).and_then(|n| scene::EFFECTS.get(n));
                Action::Effect(item.path.clone(), effect.map(|(name, _)| name.to_string()))
            }
            _ => Action::None,
        }
    }

    /// Neuer Effekt: Vorschaubild noch einmal rechnen lassen.
    pub fn set_effect(&mut self, path: &PathBuf, effect: Option<String>, loader: &Loader) {
        if let Some(item) = self.items.iter().find(|i| &i.path == path && i.remote.is_none()) {
            loader.thumbnail(path, item.poster.as_ref().unwrap_or(path), effect.as_ref());
        }
        match effect {
            Some(name) => self.effects.insert(path.clone(), name),
            None => self.effects.remove(path),
        };
        self.redraw();
    }

    /// Gelöschtes Bild aus der Auswahl nehmen; Online-Bilder lassen sich danach neu laden.
    pub fn remove(&mut self, path: &PathBuf) {
        self.downloads.remove(path);
        let keep = self.selected_path().filter(|p| p != path);
        let before = self.selected;
        self.items.retain(|i| i.remote.is_some() || &i.path != path);
        self.refilter(keep.as_ref());
        if keep.is_none() {
            self.selected = before.min(self.visible.len().saturating_sub(1));
            self.position = self.selected as f32;
        }
        self.redraw();
    }

    /// Auswahl bestätigt: vorhandene Bilder setzen, Online-Bilder erst laden.
    fn choose(&mut self, only_here: bool) -> Action {
        let Some(&n) = self.visible.get(self.selected) else { return Action::None };
        let item = &self.items[n];
        let path = item.path.clone();
        match (&item.remote, self.downloads.get(&path)) {
            (None, _) | (_, Some(Download::Done)) => Action::Apply(path, only_here),
            (_, Some(Download::Running)) => Action::None,
            (Some(remote), _) => {
                let remote = remote.clone();
                self.downloads.insert(path.clone(), Download::Running);
                self.redraw();
                Action::Download(path, remote, only_here)
            }
        }
    }

    pub fn downloaded(&mut self, path: PathBuf, ok: bool) {
        self.downloads.insert(path, if ok { Download::Done } else { Download::Failed });
        self.redraw();
    }

    pub fn thumbnail_missing(&mut self, path: PathBuf) {
        self.missing.insert(path);
        self.redraw();
    }

    pub fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(self.window, None, false);
        }
    }

    pub fn add_thumbnail(&mut self, path: PathBuf, frame: Frame) {
        unsafe {
            let bitmap = self.target.CreateBitmap(
                D2D_SIZE_U { width: frame.width, height: frame.height },
                Some(frame.bgra.as_ptr() as *const _),
                frame.width * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            );
            if let Ok(bitmap) = bitmap {
                self.thumbs.insert(path, bitmap);
                self.redraw();
            }
        }
    }

    pub fn draw(&mut self, loader: &Loader) -> Result<()> {
        let s = self.scale;
        let count = self.visible.len();
        let (from, to) = self.window();

        // Vorschaubilder anfordern, die Auswahl zuerst; weit entfernte wieder freigeben.
        let mut wanted: Vec<usize> = (from..to).collect();
        wanted.sort_by_key(|n| n.abs_diff(self.selected));
        let mut online = Vec::new();
        for &n in &wanted {
            let item = &self.items[self.visible[n]];
            if !self.thumbs.contains_key(&item.path) && self.requested.insert(item.path.clone()) {
                match &item.remote {
                    Some(remote) => online.push((&item.path, remote)),
                    None => loader.thumbnail(&item.path, item.poster.as_ref().unwrap_or(&item.path), self.effects.get(&item.path)),
                }
            }
        }
        // Der Stapel arbeitet von oben: die Auswahl zuletzt auflegen.
        for (path, remote) in online.into_iter().rev() {
            loader.online_preview(path, remote);
        }
        if self.thumbs.len() > 4 * MAX_RADIUS as usize {
            let keep: HashSet<&PathBuf> = wanted.iter().map(|&n| &self.items[self.visible[n]].path).collect();
            self.thumbs.retain(|path, _| keep.contains(path));
            self.requested.retain(|path| keep.contains(path));
        }

        let current = self.visible.get(self.selected).map(|&n| &self.items[n]);
        let theme = &self.themes[self.theme];
        let [accent, back, text] = palette(current.map_or(theme, |i| i.remote.as_ref().map_or(i.theme.as_str(), |r| r.category())));

        // Auf schmalen Monitoren schrumpft alles gemeinsam.
        let unit = s.min((self.width - 80.0 * s) / EXPANDED.0);
        let (big_w, big_h) = (EXPANDED.0 * unit, EXPANDED.1 * unit);
        let (slice_w, slice_h) = (SLICE.0 * unit, SLICE.1 * unit);
        let (spacing, skew) = (SPACING * unit, SKEW * unit);
        let step = slice_w + spacing;
        let left = (self.width - big_w) / 2.0;
        let center_y = self.height / 2.0 - 30.0 * s;

        unsafe {
            let t = self.target.clone();
            let factory = t.GetFactory()?;
            let brush = t.CreateSolidColorBrush(&color(back, 1.0), None)?;
            t.BeginDraw();
            t.Clear(Some(&color(0, 0.0)));
            self.hits.clear();

            // Außen beginnen, damit die Auswahl oben liegt.
            let mut order: Vec<usize> = if self.revealed { (from..to).collect() } else { Vec::new() };
            let position = self.position;
            order.sort_by(|a, b| (*b as f32 - position).abs().total_cmp(&(*a as f32 - position).abs()));
            for n in order {
                let item = &self.items[self.visible[n]];
                let offset = n as f32 - position;
                // 1 = aufgeklappt, 0 = Streifen
                let open = (1.0 - offset.abs()).max(0.0);
                let w = slice_w + (big_w - slice_w) * open;
                let h = slice_h + (big_h - slice_h) * open;
                let x = if offset <= 0.0 {
                    left + offset * step
                } else if offset < 1.0 {
                    left + offset * (big_w + spacing)
                } else {
                    left + big_w + spacing + (offset - 1.0) * step
                };
                let area = rect(x, center_y - h / 2.0, w, h);
                if area.right < 0.0 || area.left > self.width {
                    continue;
                }
                let shape = slanted(&factory, &area, skew)?;

                brush.SetColor(&color(back, 1.0));
                t.FillGeometry(&shape, &brush, None);
                if let Some(bitmap) = self.thumbs.get(&item.path) {
                    let size = bitmap.GetSize();
                    // Bildfüllend; der Ausschnitt wandert gegen die Laufrichtung (Parallax).
                    let zoom = (w / size.width).max(h / size.height);
                    let spare = (size.width * zoom - w) / 2.0;
                    let drift = (offset / 6.0).clamp(-1.0, 1.0) * spare * 0.7;
                    let matrix = Matrix3x2 {
                        M11: zoom,
                        M12: 0.0,
                        M21: 0.0,
                        M22: zoom,
                        M31: x - spare - drift,
                        M32: center_y - size.height * zoom / 2.0,
                    };
                    let properties = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: matrix };
                    let image = t.CreateBitmapBrush(bitmap, None, Some(&properties))?;
                    t.FillGeometry(&shape, &image, None);
                }
                brush.SetColor(&color(back, 0.42 * (1.0 - open)));
                t.FillGeometry(&shape, &brush, None);
                if n == self.selected {
                    brush.SetColor(&color(accent, 1.0));
                    t.DrawGeometry(&shape, &brush, 3.0 * s, None);
                } else {
                    brush.SetColor(&color(text, 0.28));
                    t.DrawGeometry(&shape, &brush, s, None);
                }
                // Schild mit der Art; bei Streifen in dem Teil, den die Nachbarn frei lassen.
                let (word, tone) = badge(item.kind);
                let chip_w = (word.len() as f32 * 7.0 + 18.0) * unit;
                let middle = area.left + 41.0 * unit + (chip_w / 2.0 - 27.0 * unit) * open;
                let chip = rect(middle - chip_w / 2.0, area.bottom - 30.0 * unit, chip_w, 19.0 * unit);
                let shape = slanted(&factory, &chip, 5.0 * unit)?;
                brush.SetColor(&color(0x0b0c12, 0.82));
                t.FillGeometry(&shape, &brush, None);
                brush.SetColor(&color(tone, 0.8 + 0.2 * open));
                t.DrawGeometry(&shape, &brush, s, None);
                brush.SetColor(&color(tone, 1.0));
                let wide: Vec<u16> = word.to_uppercase().encode_utf16().collect();
                t.DrawText(&wide, &self.tiny, &chip, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                self.hits.push((area, n));
            }

            if self.revealed {
                let below = center_y + big_h / 2.0 + 16.0 * s;
                let name = match current {
                    Some(item) => label(&item.name),
                    None if self.items.is_empty() => "Keine Bilder gefunden – Ordner in config.toml prüfen".into(),
                    None => format!("Keine {} hier  ·  Tab wechselt das Theme", if self.group == 0 { "Treffer" } else { GROUPS[self.group].0 }),
                };
                self.text(&name, &self.title, rect(0.0, below, self.width, 36.0 * s), &brush, text, back);

                let mut parts = vec![if theme.is_empty() { "Alle".to_string() } else { label(theme) }];
                if let Some(item) = current {
                    if theme.is_empty() && !item.theme.is_empty() {
                        parts.push(label(&item.theme));
                    }
                    match item.kind {
                        Kind::Still => parts.push("Bild".into()),
                        Kind::Gif => parts.push("GIF".into()),
                        Kind::Video => parts.push("Video".into()),
                        Kind::Layers => parts.push("Parallax".into()),
                        Kind::Scene => parts.push("Szene  ·  Echtzeit, jede Auflösung".into()),
                    }
                    if let Some(effect) = self.effects.get(&item.path) {
                        parts.push(format!("+ {effect}"));
                    }
                    let size = item.remote.as_ref().map(|r| r.size).or_else(|| self.sizes.get(&item.path).copied());
                    if let Some((width, height)) = size {
                        parts.push(format!("{width} × {height}"));
                    }
                    if let Some(remote) = &item.remote {
                        parts.push(label(remote.category()));
                        parts.push(format!("{:.1} MB", remote.bytes as f64 / 1e6).replace('.', ","));
                    }
                    parts.push(format!("{}/{count}", self.selected + 1));
                }
                let line = parts.join("  ·  ");
                self.text(&line, &self.small, rect(0.0, below + 42.0 * s, self.width, 22.0 * s), &brush, text, back);
                if let Some((item, remote)) = current.and_then(|i| Some((i, i.remote.as_ref()?))) {
                    let hint = match self.downloads.get(&item.path) {
                        Some(Download::Running) => "Wird geladen …",
                        Some(Download::Done) => "Geladen und gesetzt",
                        Some(Download::Failed) => "Laden fehlgeschlagen, Klick versucht es erneut",
                        None if item.kind == Kind::Still => "Klick oder Enter lädt das Bild",
                        None => "Klick oder Enter lädt die Animation",
                    };
                    let hint = if remote.credit.is_empty() { hint.to_string() } else { format!("{hint}  ·  {}", remote.credit) };
                    self.text(&hint, &self.small, rect(0.0, below + 98.0 * s, self.width, 22.0 * s), &brush, accent, back);
                    if !self.thumbs.contains_key(&item.path) {
                        let note = if self.missing.contains(&item.path) { "Vorschau nicht erreichbar" } else { "Vorschau lädt …" };
                        self.text(note, &self.small, rect(0.0, center_y - 10.0 * s, self.width, 22.0 * s), &brush, text, back);
                    }
                }
                if !self.filter.is_empty() {
                    let filter = format!("{}_", self.filter);
                    self.text(&filter, &self.small, rect(0.0, below + 70.0 * s, self.width, 22.0 * s), &brush, accent, back);
                }
            }
            if self.revealed {
                // Filterleiste über dem Bild; schräg wie die Streifen.
                let words = GROUPS.map(|(name, _, _)| name).into_iter().zip(self.counts).map(|(name, n)| format!("{name}  {n}"));
                let words: Vec<String> = words.collect();
                let widths: Vec<f32> = words.iter().map(|w| (w.chars().count() as f32 * 8.6 + 40.0) * s).collect();
                let mut x = (self.width - widths.iter().sum::<f32>() - 8.0 * s * (words.len() - 1) as f32) / 2.0;
                for (n, (word, w)) in words.iter().zip(widths).enumerate() {
                    let area = rect(x, center_y - big_h / 2.0 - 60.0 * s, w, 34.0 * s);
                    let tone = if n == 0 { accent } else { GROUPS[n].1 };
                    let on = n == self.group;
                    let shape = slanted(&factory, &area, 9.0 * s)?;
                    brush.SetColor(&if on { color(tone, 1.0) } else { color(back, 0.86) });
                    t.FillGeometry(&shape, &brush, None);
                    brush.SetColor(&color(tone, if on { 1.0 } else { 0.55 }));
                    t.DrawGeometry(&shape, &brush, 1.5 * s, None);
                    brush.SetColor(&if on { color(0x0b0c12, 1.0) } else { color(text, if self.counts[n] == 0 { 0.4 } else { 0.95 }) });
                    let wide: Vec<u16> = word.encode_utf16().collect();
                    let line = rect(x, area.top + 7.5 * s, w, 20.0 * s);
                    t.DrawText(&wide, &self.small, &line, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                    self.chips[n] = area;
                    x += w + 8.0 * s;
                }
                let (top, middle) = (center_y + big_h / 2.0 + 150.0 * s, self.width / 2.0);
                let look = [accent, back, text];
                let shift = if self.several { 230.0 * s } else { 0.0 };
                self.switch = self.toggle("Parallax", self.parallax, middle - shift, top, 80.0, &brush, look);
                if self.several {
                    self.span_switch = self.toggle("Alle Monitore", self.span.is_some(), middle - 13.0 * s, top, 124.0, &brush, look);
                    self.ambient_switch = self.toggle("Umgebungslicht", self.ambient, middle + 230.0 * s, top, 134.0, &brush, look);
                }
                self.autostart_switch = self.toggle("Mit Windows starten", self.autostart, middle, top + 44.0 * s, 180.0, &brush, look);
            }
            t.EndDraw(None, None)?;
            let _ = ValidateRect(self.window, None);
        }
        Ok(())
    }

    /// Schalter: Beschriftung links, Knopf rechts; liefert die Klickfläche.
    unsafe fn toggle(&self, name: &str, on: bool, middle: f32, top: f32, label: f32, brush: &ID2D1SolidColorBrush, [accent, back, text]: [u32; 3]) -> D2D_RECT_F {
        let (s, t) = (self.scale, &self.target);
        let (label, gap, knob) = (label * s, 14.0 * s, 40.0 * s);
        let left = middle - (label + gap + knob) / 2.0;
        self.text(name, &self.small, rect(left, top, label, 20.0 * s), brush, text, back);
        let pill = rect(left + label + gap, top, knob, 20.0 * s);
        let shape = D2D1_ROUNDED_RECT { rect: pill, radiusX: 10.0 * s, radiusY: 10.0 * s };
        brush.SetColor(&if on { color(accent, 1.0) } else { color(back, 0.85) });
        t.FillRoundedRectangle(&shape, brush);
        brush.SetColor(&if on { color(accent, 1.0) } else { color(text, 0.6) });
        t.DrawRoundedRectangle(&shape, brush, 1.5 * s, None);
        let point = D2D_POINT_2F { x: if on { pill.right } else { pill.left + 20.0 * s } - 10.0 * s, y: top + 10.0 * s };
        brush.SetColor(&if on { color(back, 1.0) } else { color(text, 0.8) });
        t.FillEllipse(&D2D1_ELLIPSE { point, radiusX: 6.0 * s, radiusY: 6.0 * s }, brush);
        rect(left - 6.0 * s, top - 6.0 * s, label + gap + knob + 12.0 * s, 32.0 * s)
    }

    /// Schrift mit Kontur, damit sie auf jedem Hintergrund lesbar bleibt.
    unsafe fn text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        area: D2D_RECT_F,
        brush: &ID2D1SolidColorBrush,
        front: u32,
        back: u32,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let draw = |dx: f32, dy: f32| {
            let d = 1.5 * self.scale;
            let moved = D2D_RECT_F {
                left: area.left + dx * d,
                top: area.top + dy * d,
                right: area.right + dx * d,
                bottom: area.bottom + dy * d,
            };
            self.target.DrawText(&wide, format, &moved, brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        };
        brush.SetColor(&color(back, 0.7));
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-0.7, -0.7), (0.7, -0.7), (-0.7, 0.7), (0.7, 0.7)] {
            draw(dx, dy);
        }
        brush.SetColor(&color(front, 1.0));
        draw(0.0, 0.0);
    }
}

/// Nach rechts geneigtes Parallelogramm.
unsafe fn slanted(factory: &ID2D1Factory, area: &D2D_RECT_F, skew: f32) -> Result<ID2D1PathGeometry> {
    let point = |x, y| D2D_POINT_2F { x, y };
    let shape = factory.CreatePathGeometry()?;
    let sink = shape.Open()?;
    sink.BeginFigure(point(area.left + skew, area.top), D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLine(point(area.right, area.top));
    sink.AddLine(point(area.right - skew, area.bottom));
    sink.AddLine(point(area.left, area.bottom));
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    sink.Close()?;
    Ok(shape)
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let low = |v: isize| (v & 0xffff) as i16 as i32;
    match message {
        WM_KEYDOWN => win::push(Event::PickerKey(wparam.0 as u16)),
        WM_CHAR => {
            if let Some(c) = char::from_u32(wparam.0 as u32) {
                win::push(Event::PickerChar(c));
            }
        }
        WM_LBUTTONUP => win::push(Event::PickerClick(low(lparam.0), low(lparam.0 >> 16))),
        WM_RBUTTONUP => win::push(Event::PickerMenu(low(lparam.0), low(lparam.0 >> 16))),
        WM_MOUSEWHEEL => win::push(Event::PickerWheel(low((wparam.0 >> 16) as isize))),
        WM_ACTIVATE if wparam.0 & 0xffff == 0 => win::push(Event::PickerDeactivated),
        WM_PAINT => {
            let _ = ValidateRect(window, None);
            win::push(Event::PickerPaint);
        }
        WM_ERASEBKGND => return LRESULT(1),
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}
