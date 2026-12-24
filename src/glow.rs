//! Umgebungslicht: Nachbarmonitore leuchten in den Farben des Hauptmonitors.
use crate::gfx::{compile, Gfx, Surface};
use std::time::{Duration, Instant};
use windows::core::{s, Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;
/// Öfter als so wird das Licht nicht nachgezogen.
const STEP: Duration = Duration::from_millis(15);
/// So lange gleitet es nach der letzten Änderung noch nach.
const SETTLE: Duration = Duration::from_millis(1500);

const SHADER: &str = r#"
cbuffer C : register(b0) { float4 part; float2 size; float strength; float aspect; };
Texture2D tex : register(t0);
SamplerState smp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

V vs(uint id : SV_VertexID) {
    V o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

// Bild des Hauptmonitors weit weichzeichnen. Leuchtende und satte Stellen zählen mehr,
// sonst bliebe von Lichtern vor dunklem Grund nur Schwarz übrig.
float4 gather(V i) : SV_Target {
    float level = max(log2(size.y / 24), 0);
    float4 sum = 0;
    [loop] for (int y = -6; y <= 6; y++)
        [loop] for (int x = -6; x <= 6; x++) {
            float2 at = i.uv + float2(x * .045 / aspect, y * .045);
            float3 c = tex.SampleLevel(smp, at, level).rgb;
            float high = max(c.r, max(c.g, c.b)), low = min(c.r, min(c.g, c.b));
            float w = exp(-(x * x + y * y) / 11.0) * (.08 + .7 * high + 3 * (high - low) * high);
            sum += float4(c * c, 1) * w;
        }
    return float4(sum.rgb / sum.a, 1) * strength;
}

// Zweiter Durchgang: nimmt einzelnen Lichtern den harten Rand.
float4 soften(V i) : SV_Target {
    float4 sum = 0;
    [loop] for (int y = -6; y <= 6; y++)
        [loop] for (int x = -6; x <= 6; x++) {
            float2 at = i.uv + float2(x * .05 / aspect, y * .05);
            sum += float4(tex.SampleLevel(smp, at, 0).rgb, 1) * exp(-(x * x + y * y) / 11.0);
        }
    return float4(sum.rgb / sum.a, 1);
}

// Lage im Bild des Hauptmonitors; außerhalb wird es am Rand gespiegelt fortgesetzt.
float2 fold(float2 m) { return m < 0 ? min(-m * .5, 1) : m > 1 ? 1 - min((m - 1) * .5, 1) : m; }

float4 light(V i) : SV_Target {
    float2 m = part.xy + i.uv * part.zw;
    float far = length(max(max(-m, m - 1), 0) * float2(aspect, 1));
    float3 c = sqrt(max(tex.SampleLevel(smp, fold(m), 0).rgb, 0));
    float grey = dot(c, float3(.3, .59, .11));
    c = max(lerp(grey, c, 1.25), 0) * lerp(1, .5, smoothstep(0, 1.5, far));
    // Dunkle Bilder leuchten etwas kräftiger; Schwarz bleibt schwarz.
    c *= lerp(1.9, 1, smoothstep(.05, .5, max(c.r, max(c.g, c.b))));
    // Feines Rauschen gegen Farbstufen im Verlauf.
    float noise = frac(52.9829189 * frac(dot(i.pos.xy, float2(.06711056, .00583715))));
    return float4(saturate(c + (noise - .5) / 255), 1) * strength;
}
"#;

#[repr(C)]
struct Constants {
    part: [f32; 4],
    size: [f32; 2],
    strength: f32,
    aspect: f32,
}

/// Verkleinerbare Kopie des Hauptmonitors.
struct Copy {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: [f32; 2],
}

/// Kleine Zeichenfläche, aus der auch gelesen wird.
struct Small {
    view: ID3D11ShaderResourceView,
    target: ID3D11RenderTargetView,
}

impl Small {
    fn new(gfx: &Gfx) -> Result<Small> {
        let (mut texture, mut view, mut target) = (None, None, None);
        unsafe {
            // Fließkomma: das Nachgleiten bliebe sonst an den 256 Stufen hängen.
            let desc = D3D11_TEXTURE2D_DESC {
                Width: WIDTH,
                Height: HEIGHT,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                ..Default::default()
            };
            gfx.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.unwrap();
            gfx.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            gfx.device.CreateRenderTargetView(&texture, None, Some(&mut target))?;
        }
        Ok(Small { view: view.unwrap(), target: target.unwrap() })
    }
}

pub struct Glow {
    vertex: ID3D11VertexShader,
    gather: ID3D11PixelShader,
    light: ID3D11PixelShader,
    constants: ID3D11Buffer,
    soften: ID3D11PixelShader,
    /// Gleitet dem Bild nach.
    trail: Small,
    /// Daraus noch einmal weichgezeichnet; das sieht man.
    soft: Small,
    copy: Option<Copy>,
    captured: Option<Instant>,
    stepped: Option<Instant>,
}

/// Lage eines Monitors, gemessen in Breite und Höhe des Hauptmonitors.
fn place(main: &RECT, own: &RECT) -> [f32; 4] {
    let (width, height) = ((main.right - main.left).max(1) as f32, (main.bottom - main.top).max(1) as f32);
    [
        (own.left - main.left) as f32 / width,
        (own.top - main.top) as f32 / height,
        (own.right - own.left) as f32 / width,
        (own.bottom - own.top) as f32 / height,
    ]
}

impl Glow {
    pub fn new(gfx: &Gfx) -> Result<Glow> {
        let code = |entry, target| compile(SHADER, entry, target).expect("Shader");
        let (mut vertex, mut gather, mut soften, mut light) = (None, None, None, None);
        unsafe {
            gfx.device.CreateVertexShader(&code(s!("vs"), s!("vs_4_0")), None, Some(&mut vertex))?;
            gfx.device.CreatePixelShader(&code(s!("gather"), s!("ps_4_0")), None, Some(&mut gather))?;
            gfx.device.CreatePixelShader(&code(s!("soften"), s!("ps_4_0")), None, Some(&mut soften))?;
            gfx.device.CreatePixelShader(&code(s!("light"), s!("ps_4_0")), None, Some(&mut light))?;
        }
        Ok(Glow {
            vertex: vertex.unwrap(),
            gather: gather.unwrap(),
            light: light.unwrap(),
            constants: gfx.constant_buffer(std::mem::size_of::<Constants>())?,
            soften: soften.unwrap(),
            trail: Small::new(gfx)?,
            soft: Small::new(gfx)?,
            copy: None,
            captured: None,
            stepped: None,
        })
    }

    /// Altes Licht verwerfen, etwa weil der Hauptmonitor inzwischen etwas anderes zeigt.
    pub fn reset(&mut self) {
        self.captured = None;
        self.stepped = None;
    }

    pub fn captured(&self) -> bool {
        self.captured.is_some()
    }

    /// Gibt es schon Licht zum Zeigen?
    pub fn ready(&self) -> bool {
        self.stepped.is_some()
    }

    /// Das fertig gezeichnete Bild des Hauptmonitors übernehmen (vor `present`).
    pub fn capture(&mut self, gfx: &Gfx, surface: &Surface, now: Instant) -> Result<()> {
        unsafe {
            let source: ID3D11Texture2D = surface.target.GetResource()?.cast()?;
            let size = [surface.width as f32, surface.height as f32];
            if self.copy.as_ref().is_none_or(|c| c.size != size) {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                source.GetDesc(&mut desc);
                desc.MipLevels = 0;
                desc.Usage = D3D11_USAGE_DEFAULT;
                desc.BindFlags = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32;
                desc.CPUAccessFlags = 0;
                desc.MiscFlags = D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32;
                let (mut texture, mut view) = (None, None);
                gfx.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                let texture: ID3D11Texture2D = texture.unwrap();
                gfx.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
                self.copy = Some(Copy { texture, view: view.unwrap(), size });
            }
            let copy = self.copy.as_ref().unwrap();
            gfx.context.CopySubresourceRegion(&copy.texture, 0, 0, 0, 0, &source, 0, None);
            gfx.context.GenerateMips(&copy.view);
        }
        self.captured = Some(now);
        Ok(())
    }

    /// Licht ein Stück zum aktuellen Bild ziehen. Liefert, ob es sich geändert hat und wann es weitergeht.
    pub fn step(&mut self, gfx: &Gfx, now: Instant) -> (bool, Option<Instant>) {
        let (Some(captured), Some(copy)) = (self.captured, &self.copy) else { return (false, None) };
        let strength = match self.stepped {
            // Seit dem letzten Schritt längst angekommen und nichts Neues dazu.
            Some(last) if last >= captured + SETTLE => return (false, None),
            Some(last) if now < last + STEP => return (false, Some(last + STEP)),
            Some(last) => 1.0 - (-(now - last).as_secs_f32().min(0.1) * 6.0).exp(),
            None => 1.0,
        };
        let constants = Constants { part: [0.0; 4], size: copy.size, strength, aspect: copy.size[0] / copy.size[1] };
        unsafe {
            let c = &gfx.context;
            gfx.bind();
            c.OMSetRenderTargets(Some(&[Some(self.trail.target.clone())]), None);
            let viewport = D3D11_VIEWPORT { Width: WIDTH as f32, Height: HEIGHT as f32, MaxDepth: 1.0, ..Default::default() };
            c.RSSetViewports(Some(&[viewport]));
            self.pass(gfx, &self.gather, &copy.view, &constants);
            c.OMSetRenderTargets(Some(&[Some(self.soft.target.clone())]), None);
            self.pass(gfx, &self.soften, &self.trail.view, &constants);
        }
        self.stepped = Some(now);
        (true, Some(now + STEP))
    }

    /// Licht über die ganze Fläche eines Nachbarn legen; `strength` 0..1 blendet es ein.
    pub fn draw(&self, gfx: &Gfx, main: &RECT, own: &RECT, strength: f32) {
        let aspect = (main.right - main.left) as f32 / (main.bottom - main.top).max(1) as f32;
        let constants = Constants { part: place(main, own), size: [0.0; 2], strength, aspect };
        unsafe { self.pass(gfx, &self.light, &self.soft.view, &constants) };
    }

    unsafe fn pass(&self, gfx: &Gfx, pixel: &ID3D11PixelShader, texture: &ID3D11ShaderResourceView, constants: &Constants) {
        let c = &gfx.context;
        c.UpdateSubresource(&self.constants, 0, None, constants as *const _ as *const _, 0, 0);
        c.VSSetShader(&self.vertex, None);
        c.PSSetShader(pixel, None);
        c.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
        c.PSSetShaderResources(0, Some(&[Some(texture.clone())]));
        c.Draw(3, 0);
        // Sonst bliebe das Ziel des nächsten Durchgangs noch als Quelle gebunden.
        c.PSSetShaderResources(0, Some(&[None]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_lie_outside_the_main_picture() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let main = rect(0, 0, 3440, 1440);
        assert_eq!(place(&main, &main), [0.0, 0.0, 1.0, 1.0]);
        let left = place(&main, &rect(-1080, 0, 0, 1440));
        assert_eq!((left[0], left[0] + left[2]), (-1080.0 / 3440.0, 0.0));
        let above = place(&main, &rect(510, -1440, 3070, 0));
        assert_eq!((above[1], above[3]), (-1.0, 1.0));
    }

    /// Links rot, rechts blau: jede Seite leuchtet in ihrer Farbe.
    #[test]
    fn light_follows_the_nearest_side() {
        let gfx = Gfx::new().unwrap();
        let mut glow = Glow::new(&gfx).unwrap();
        let main = gfx.offscreen(128, 64).unwrap();
        let pixels: Vec<u8> = (0..128 * 64).flat_map(|n| if n % 128 < 64 { [0, 0, 200, 255] } else { [200, 0, 0, 255] }).collect();
        let picture = gfx.texture(128, 64, Some(&pixels)).unwrap();
        gfx.begin(&main);
        gfx.draw(&main, &crate::gfx::View::whole(&main), &picture, false, (0.0, 1.0), 0.0, [0.0; 2]);
        let now = Instant::now();
        assert!(!glow.ready());
        glow.capture(&gfx, &main, now).unwrap();
        assert!(glow.step(&gfx, now).0 && glow.ready());
        assert!(!glow.step(&gfx, now).0);
        let shine = |left: i32| {
            let side = gfx.offscreen(32, 64).unwrap();
            gfx.begin(&side);
            glow.draw(&gfx, &RECT { left: 0, top: 0, right: 128, bottom: 64 }, &RECT { left, top: 0, right: left + 32, bottom: 64 }, 1.0);
            let out = gfx.read(&side).unwrap();
            let at = (32 * 32 + 16) * 4;
            (out[at] as i32, out[at + 2] as i32)
        };
        let ((blue, red), (blue2, red2)) = (shine(-32), shine(128));
        assert!(red > 120 && blue < 40, "links {red} {blue}");
        assert!(blue2 > 120 && red2 < 40, "rechts {red2} {blue2}");
    }
}
