//! Echtzeit-Szenen: eine `.szene`-Datei ist HLSL-Code für Hintergrund und Partikel.
use crate::gfx::{compile, Gfx, Texture, View};
use crate::loader::Frame;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{Result, PCSTR};
use windows::Win32::Graphics::Direct3D11::*;

const PRELUDE: &str = include_str!("szene.hlsl");
/// Nach dem Code der Szene: Einstiegspunkte für die Grafikkarte.
const ENTRY: &str = r#"
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
struct T { float4 pos : SV_Position; float2 q : TEXCOORD0; float2 uv : TEXCOORD1; nointerpolation float4 farbe : COLOR; nointerpolation float form : FORM; };

V vs(uint id : SV_VertexID) {
    V o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
#ifdef EFFEKT
#ifdef SCHICHT
float4 ps(V i) : SV_Target {
    float a = maske(i.uv);
    if (a <= 0) discard;
    float2 uv = ausschnitt.xy + i.uv * ausschnitt.zw;
    return saturate(schicht(uv, (uv - .5) * float2(seiten, -1))) * a;
}
#endif
#else
float4 ps(V i) : SV_Target {
    float a = maske(i.uv);
    if (a <= 0) discard;
    float2 uv = ausschnitt.xy + i.uv * ausschnitt.zw;
    float3 c = saturate(hintergrund(uv, (uv - .5) * float2(seiten, -1)));
    // Feines Rauschen gegen Streifen in dunklen Verläufen.
    c += (zufall(i.pos.xy + frac(zeit) * 61) - .5) / 255;
    return float4(c, 1) * a;
}
#endif
#ifdef PARTIKEL
T tvs(uint n : SV_VertexID) {
    uint id = n / 6, e = n % 6;
    float2 q = float2(e == 1 || e == 2 || e == 5, e == 1 || e == 4 || e == 5) * 2 - 1; // im Uhrzeigersinn, sonst unsichtbar
    Teil t = teil(id, zufall4(id));
    float lang = length(t.strecke);
    float2 x = lang > 1e-6 ? t.strecke / lang : float2(1, 0);
    // Nie kleiner als ein Bildpunkt, sonst flimmert es; dafür dunkler.
    float radius = max(t.groesse, 1.0 / groesse.y);
    float dunkler = saturate(t.groesse / radius);
    float2 p = t.ort + x * q.x * (radius + lang) + float2(-x.y, x.x) * q.y * radius;
    T o;
    o.uv = (float2(p.x / seiten + .5, .5 - p.y) - ausschnitt.xy) / ausschnitt.zw;
    o.pos = t.groesse > 0 ? float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1) : float4(9, 9, 0, 1);
    o.q = q;
    o.farbe = float4(t.farbe * dunkler * dunkler, t.deckung * dunkler);
    o.form = t.form;
    return o;
}
float4 tps(T i) : SV_Target {
    float d = length(i.q), w = fwidth(d) + 1e-4, a;
    if (i.form > 32) a = schrift(float2(i.q.x + .5, .5 - i.q.y * .5), uint(i.form + .5), fwidth(i.q.y) * .5);
    else if (i.form < .5) { a = saturate(1 - d); a *= a; }
    else if (i.form < 1.5) a = 1 - smoothstep(1 - max(w, .15), 1, d);
    else if (i.form < 2.5) a = (1 - smoothstep(1 - w, 1, d)) * (.12 + .88 * smoothstep(.6, .95, d));
    else {
        float2 q = i.q; q.x = q.x * .5 + .5;
        float rand = sin(PI * pow(saturate(q.x), .75)) * .85;
        a = 1 - smoothstep(rand - .12, rand, abs(q.y));
        a *= 1 - .6 * smoothstep(.12, 0, abs(q.y)) * step(.86, q.x);
    }
    a *= maske(i.uv);
    return float4(i.farbe.rgb * a, i.farbe.a * a);
}
#endif
"#;

/// Durchsichtige Schichten für jedes Wallpaper; Name wie im Menü.
pub const EFFECTS: [(&str, &str); 10] = [
    ("Schnee", include_str!("../effekte/Schnee.szene")),
    ("Regen", include_str!("../effekte/Regen.szene")),
    ("Nebel", include_str!("../effekte/Nebel.szene")),
    ("Glühwürmchen", include_str!("../effekte/Glühwürmchen.szene")),
    ("Funken", include_str!("../effekte/Funken.szene")),
    ("Lichtstaub", include_str!("../effekte/Lichtstaub.szene")),
    ("Kirschblüten", include_str!("../effekte/Kirschblüten.szene")),
    ("Herbstlaub", include_str!("../effekte/Herbstlaub.szene")),
    ("Sternschnuppen", include_str!("../effekte/Sternschnuppen.szene")),
    ("Blasen", include_str!("../effekte/Blasen.szene")),
];

/// Unter diesem Pfad lädt `read` einen eingebauten Effekt.
pub fn effect_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{name}.effekt"))
}

/// Fertig übersetzt, aber noch an keine Grafikkarte gebunden.
pub struct Code {
    font: bool,
    vertex: Vec<u8>,
    /// Effekte ohne Schicht bestehen nur aus Teilchen.
    pixel: Option<Vec<u8>>,
    particles: Option<(u32, Vec<u8>, Vec<u8>)>,
}

/// Zeile `// partikel: 5000` im Kopf der Datei.
fn particle_count(text: &str) -> u32 {
    let mut lines = text.lines().filter_map(|l| l.trim().strip_prefix("//")?.trim().strip_prefix("partikel:"));
    lines.next().and_then(|n| n.trim().parse().ok()).unwrap_or(0u32).min(200_000)
}

/// Zeilen `// text: …` im Kopf: Quelltext, den die Szene mit `buchstabe(zeile, spalte)` zeichnen kann.
const LINE: usize = 64;

fn text_table(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("// text:")).map(|l| l.strip_prefix(' ').unwrap_or(l)).collect();
    if lines.is_empty() {
        return String::new();
    }
    let mut numbers = Vec::new();
    for line in &lines {
        let mut cells = highlight(line);
        cells.resize(LINE, 0);
        numbers.extend(cells.chunks(2).map(|pair| (pair[0] as u32 | (pair[1] as u32) << 16).to_string()));
    }
    format!(
        "static const int ZEILEN = {};\nstatic const uint4 TEXTDATEN[{}] = {{{}}};\n\
         uint buchstabe(int z, int s) {{ if (s < 0 || s >= {LINE}) return 0; z = ((z % ZEILEN) + ZEILEN) % ZEILEN; \
         uint4 v = TEXTDATEN[z * {} + s / 8]; return (v[(uint(s) % 8) / 2] >> ((uint(s) % 2) * 16)) & 0xffff; }}\n\
         // q in Zeichen (x) und Zeilen (y, nach unten); w wie bei `schrift`.\n\
         float3 code(float2 q, float w) {{ int2 i = int2(floor(q)); uint b = buchstabe(i.y, i.x & 63); return syntax(b) * schrift(frac(q), b & 255, w); }}\n",
        lines.len(),
        lines.len() * LINE / 8,
        numbers.join(","),
        LINE / 8,
    )
}

/// Einfache Einfärbung: 1 Schlüsselwort, 2 Zeichenkette, 3 Zahl, 4 Kommentar, 5 Funktion, 6 Satzzeichen, 7 Typ.
fn highlight(line: &str) -> Vec<u16> {
    const WORDS: &str = " fn let mut pub impl struct enum match if else for while loop return use mod const static async await self import from def class in as type trait where break continue function var new try catch throw export default int void char float double bool unsigned include define select insert into values git cargo sudo true false null None Some Ok Err and or not with yield lambda ";
    let chars: Vec<char> = line.chars().map(|c| if c.is_ascii() { c } else { '?' }).take(LINE).collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let rest: String = chars[at..].iter().collect();
        let (end, class) = if rest.starts_with("//") || rest.starts_with("# ") || rest.starts_with("/*") {
            (chars.len(), 4)
        } else if c == '"' || c == '\'' {
            let close = chars[at + 1..].iter().position(|&d| d == c);
            (close.map_or(at + 1, |n| at + n + 2), if close.is_some() { 2 } else { 6 })
        } else if c.is_ascii_digit() {
            (at + chars[at..].iter().take_while(|d| d.is_ascii_alphanumeric() || **d == '.').count(), 3)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = at + chars[at..].iter().take_while(|d| d.is_ascii_alphanumeric() || **d == '_').count();
            let word: String = chars[at..end].iter().collect();
            let class = if WORDS.contains(&format!(" {word} ")) {
                1
            } else if matches!(chars.get(end), Some('(') | Some('!')) {
                5
            } else if c.is_ascii_uppercase() {
                7
            } else {
                0
            };
            (end, class)
        } else {
            (at + 1, 6)
        };
        out.extend(chars[at..end].iter().map(|&d| if d == ' ' { 0 } else { d as u16 | class << 8 }));
        at = end;
    }
    out
}

/// Das Schriftbild, einmal entpackt.
fn font() -> Option<&'static Frame> {
    static FONT: std::sync::OnceLock<Option<Frame>> = std::sync::OnceLock::new();
    let load = || {
        let image = image::load_from_memory(include_bytes!("schrift.png")).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        Some(Frame { width, height, bgra: image.into_raw(), delay: Duration::ZERO })
    };
    FONT.get_or_init(load).as_ref()
}

pub fn read(path: &Path) -> std::result::Result<Code, String> {
    if path.extension().is_some_and(|e| e == "effekt") {
        let name = path.file_stem().unwrap_or_default();
        let (_, text) = EFFECTS.iter().find(|(n, _)| name == *n).ok_or("Unbekannter Effekt")?;
        return build(text);
    }
    build(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}

fn build(text: &str) -> std::result::Result<Code, String> {
    let count = particle_count(text);
    let effect = text.lines().any(|l| l.trim() == "// effekt");
    let full = !effect || text.contains("schicht(");
    let mut define = String::new();
    for (on, name) in [(count > 0, "PARTIKEL"), (effect, "EFFEKT"), (effect && full, "SCHICHT")] {
        if on {
            define += &format!("#define {name}\n");
        }
    }
    // `#line 1` lässt Fehlermeldungen auf die Zeilen der Szene zeigen.
    let source = format!("{define}{PRELUDE}\n{}\n#line 1\n{}\n{ENTRY}", text_table(text), text.trim_start_matches('\u{feff}'));
    // Große Szenen brauchen Sekunden; die vier Teile werden deshalb gleichzeitig übersetzt.
    let source = &source;
    let [vertex, pixel, fly, dot] = std::thread::scope(|threads| {
        let parts = [(true, "vs\0", "vs_5_0\0"), (full, "ps\0", "ps_5_0\0"), (count > 0, "tvs\0", "vs_5_0\0"), (count > 0, "tps\0", "ps_5_0\0")];
        let jobs = parts.map(|(on, entry, target)| on.then(|| threads.spawn(move || compile(source, PCSTR(entry.as_ptr()), PCSTR(target.as_ptr())))));
        jobs.map(|job| job.map(|job| job.join().unwrap_or_else(|_| Err("Übersetzer abgestürzt".into()))).transpose())
    });
    Ok(Code {
        font: ["schrift", "buchstabe", "form"].iter().any(|word| text.contains(word)),
        vertex: vertex?.unwrap_or_default(),
        pixel: pixel?,
        particles: fly?.zip(dot?).map(|(v, p)| (count, v, p)),
    })
}

#[repr(C)]
struct Constants {
    size: [f32; 2],
    time: f32,
    mode: f32,
    mouse: [f32; 2],
    progress: f32,
    aspect: f32,
    part: [f32; 4],
}

pub struct Scene {
    vertex: ID3D11VertexShader,
    pixel: Option<ID3D11PixelShader>,
    particles: Option<(u32, ID3D11VertexShader, ID3D11PixelShader)>,
    constants: ID3D11Buffer,
    font: Option<Texture>,
    /// Läuft nur, solange die Szene zu sehen ist.
    time: f64,
    last: Instant,
    due: Instant,
    step: Duration,
    paused: bool,
}

/// Danach beginnt die Zeit von vorn, sonst würden die Bewegungen ungenau.
const WRAP: f64 = 4.0 * 3600.0;

impl Scene {
    pub fn new(gfx: &Gfx, code: &Code, fps: u32) -> Result<Scene> {
        unsafe {
            let vertex = |bytes: &[u8]| -> Result<ID3D11VertexShader> {
                let mut shader = None;
                gfx.device.CreateVertexShader(bytes, None, Some(&mut shader))?;
                Ok(shader.unwrap())
            };
            let pixel = |bytes: &[u8]| -> Result<ID3D11PixelShader> {
                let mut shader = None;
                gfx.device.CreatePixelShader(bytes, None, Some(&mut shader))?;
                Ok(shader.unwrap())
            };
            let now = Instant::now();
            Ok(Scene {
                vertex: vertex(&code.vertex)?,
                pixel: code.pixel.as_deref().map(pixel).transpose()?,
                particles: match &code.particles {
                    Some((count, v, p)) => Some((*count, vertex(v)?, pixel(p)?)),
                    None => None,
                },
                constants: gfx.constant_buffer(std::mem::size_of::<Constants>())?,
                font: match font().filter(|_| code.font) {
                    Some(f) => Some(gfx.texture(f.width, f.height, Some(&f.bgra))?),
                    None => None,
                },
                time: 20.0,
                last: now,
                due: now,
                step: Duration::from_secs_f64(1.0 / fps.clamp(5, 240) as f64),
                paused: false,
            })
        }
    }

    pub fn update(&mut self, now: Instant) -> bool {
        if self.paused || now < self.due {
            return false;
        }
        self.time = (self.time + (now - self.last).as_secs_f64().min(0.25)) % WRAP;
        self.last = now;
        self.due += self.step;
        if self.due < now {
            self.due = now + self.step;
        }
        true
    }

    pub fn next_wake(&self) -> Option<Instant> {
        (!self.paused).then_some(self.due)
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused && !paused {
            self.last = Instant::now();
            self.due = self.last;
        }
        self.paused = paused;
    }

    pub fn draw(&self, gfx: &Gfx, view: &View, (mode, progress): (f32, f32), look: [f32; 2]) {
        let constants = Constants {
            size: view.size,
            time: self.time as f32,
            mode,
            mouse: [look[0] * 0.5 * view.aspect(), -look[1] * 0.5],
            progress,
            aspect: view.aspect(),
            part: view.part,
        };
        unsafe {
            let c = &gfx.context;
            c.UpdateSubresource(&self.constants, 0, None, &constants as *const _ as *const _, 0, 0);
            let buffer = [Some(self.constants.clone())];
            c.VSSetConstantBuffers(0, Some(&buffer));
            c.PSSetConstantBuffers(0, Some(&buffer));
            if let Some(font) = &self.font {
                let view = [Some(font.view.clone())];
                c.VSSetShaderResources(0, Some(&view));
                c.PSSetShaderResources(0, Some(&view));
                c.VSSetSamplers(0, Some(&[Some(gfx.sampler.clone())]));
            }
            if let Some(pixel) = &self.pixel {
                c.VSSetShader(&self.vertex, None);
                c.PSSetShader(pixel, None);
                c.Draw(3, 0);
            }
            if let Some((count, vertex, pixel)) = &self.particles {
                c.VSSetShader(vertex, None);
                c.PSSetShader(pixel, None);
                c.Draw(count * 6, 0);
            }
        }
        gfx.bind();
    }
}

/// Standbild einer Szene, gerechnet auf einem eigenen Device (für Hintergrund-Threads).
pub fn preview(path: &Path, width: u32, height: u32, time: f64, under: Option<&Frame>) -> std::result::Result<Frame, String> {
    still(&read(path)?, width, height, time, under)
}

/// Bild mit einem Effekt darüber, in der Größe des Bildes.
pub fn overlay(effect: &Path, under: &Frame) -> std::result::Result<Frame, String> {
    still(&read(effect)?, under.width, under.height, 20.0, Some(under))
}

fn still(code: &Code, width: u32, height: u32, time: f64, under: Option<&Frame>) -> std::result::Result<Frame, String> {
    let render = || -> Result<Frame> {
        let gfx = Gfx::new()?;
        let surface = gfx.offscreen(width, height)?;
        let mut scene = Scene::new(&gfx, code, 60)?;
        scene.time = time;
        gfx.begin(&surface);
        let view = View::whole(&surface);
        if let Some(under) = under {
            let texture = gfx.texture(under.width, under.height, Some(&under.bgra))?;
            gfx.draw(&surface, &view, &texture, false, (0.0, 1.0), 0.0, [0.0; 2]);
        }
        scene.draw(&gfx, &view, (0.0, 1.0), [0.0; 2]);
        let bgra = gfx.read(&surface)?;
        Ok(Frame { width, height, bgra, delay: Duration::ZERO })
    };
    render().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_header() {
        assert_eq!(particle_count("// Titel\n// partikel: 5000\nfloat3 x;"), 5000);
        assert_eq!(particle_count("float3 x;"), 0);
        assert_eq!(particle_count("// partikel: 999999999"), 200_000);
    }

    #[test]
    fn source_text_is_coloured() {
        let cells = highlight("let x = f(\"a b\"); // ok");
        let class = |n: usize| cells[n] >> 8;
        assert_eq!((class(0), class(8), class(10), class(18)), (1, 5, 2, 4));
        assert_eq!(cells[3], 0);
        assert!(text_table("// text: a\n// text:   b\nfloat x;").contains("ZEILEN = 2"));
        assert!(text_table("float x;").is_empty());
    }

    /// Alle mitgelieferten Szenen müssen sich übersetzen lassen.
    #[test]
    fn scenes_compile() {
        let list = |folder: &Path| -> Vec<PathBuf> { std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).collect() };
        let (folders, mut files): (Vec<_>, Vec<_>) = list(&Path::new(env!("CARGO_MANIFEST_DIR")).join("szenen")).into_iter().partition(|p| p.is_dir());
        files.extend(folders.iter().flat_map(|f| list(f)));
        assert!(!files.is_empty());
        std::thread::scope(|scope| {
            let jobs: Vec<_> = files.iter().map(|f| (f, scope.spawn(move || read(f).err()))).collect();
            let effects: Vec<_> = EFFECTS.iter().map(|(n, _)| (n, scope.spawn(move || read(&effect_path(n)).err()))).collect();
            for (name, job) in effects {
                assert_eq!(job.join().unwrap(), None, "{name}");
            }
            let errors: Vec<_> = jobs.into_iter().filter_map(|(f, j)| Some((f, j.join().unwrap()?))).collect();
            assert!(errors.is_empty(), "{errors:#?}");
        });
    }
}
