//! Direct3D 11: eine Pipeline für Bilder, GIF-Frames und Videoframes samt Übergängen.
use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const SHADER: &str = r#"
cbuffer C : register(b0) { float2 uvScale; float2 uvOffset; float progress; float mode; float aspect; float layer; };
Texture2D tex : register(t0);
SamplerState smp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

V vs(uint id : SV_VertexID) {
    V o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

float4 ps(V i) : SV_Target {
    float4 c = tex.Sample(smp, i.uv * uvScale + uvOffset);
    // Nur Parallax-Ebenen sind durchsichtig (vormultipliziert); sonst Alpha ignorieren.
    if (layer < 0.5) c.a = 1;
    float a = 1;
    if (mode > 0.5 && mode < 1.5) {
        a = progress;
    } else if (mode > 1.5 && mode < 2.5) {
        float d = (i.uv.x + (1 - i.uv.y) * 0.35) / 1.35;
        a = saturate((progress * 1.05 - d) / 0.05);
    } else if (mode > 2.5) {
        float2 half_size = float2(aspect, 1) * 0.5;
        float d = length((i.uv - 0.5) * float2(aspect, 1)) / length(half_size);
        a = saturate((progress * 1.05 - d) / 0.05);
    }
    return c * a;
}
"#;

#[repr(C)]
struct Constants {
    uv_scale: [f32; 2],
    uv_offset: [f32; 2],
    progress: f32,
    mode: f32,
    aspect: f32,
    layer: f32,
}

#[derive(Clone)]
pub struct Texture {
    pub texture: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    pub width: u32,
    pub height: u32,
}

pub struct Surface {
    /// Fehlt beim Zeichnen in den Speicher.
    chain: Option<IDXGISwapChain1>,
    pub target: ID3D11RenderTargetView,
    pub width: u32,
    pub height: u32,
}

/// Welcher Teil des ganzen Bildes auf eine Fläche kommt; beim Strecken über mehrere Monitore nur ein Ausschnitt.
#[derive(Clone, Copy)]
pub struct View {
    /// Größe des ganzen Bildes in Bildpunkten.
    pub size: [f32; 2],
    /// Links, oben, Breite, Höhe als Anteil davon.
    pub part: [f32; 4],
}

impl View {
    pub fn whole(surface: &Surface) -> View {
        View { size: [surface.width as f32, surface.height as f32], part: [0.0, 0.0, 1.0, 1.0] }
    }

    pub fn aspect(&self) -> f32 {
        self.size[0] / self.size[1]
    }
}

pub struct Gfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    pub sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    constants: ID3D11Buffer,
}

pub fn compile(source: &str, entry: PCSTR, target: PCSTR) -> std::result::Result<Vec<u8>, String> {
    unsafe {
        let bytes = |blob: &ID3DBlob| std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec();
        let (mut code, mut messages) = (None, None);
        let result = D3DCompile(source.as_ptr() as *const _, source.len(), None, None, None, entry, target, 0, 0, &mut code, Some(&mut messages));
        match (result, code) {
            (Ok(()), Some(code)) => Ok(bytes(&code)),
            (Err(e), _) => Err(messages.map_or(e.to_string(), |m| String::from_utf8_lossy(&bytes(&m)).trim_end_matches('\0').trim().to_string())),
            _ => Err("Shader ohne Ergebnis".into()),
        }
    }
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.unwrap();
            let context: ID3D11DeviceContext = context.unwrap();
            // Media Foundation dekodiert auf eigenen Threads mit demselben Device.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let vs_code = compile(SHADER, s!("vs"), s!("vs_4_0")).expect("Shader");
            let ps_code = compile(SHADER, s!("ps"), s!("ps_4_0")).expect("Shader");
            let mut vertex = None;
            device.CreateVertexShader(&vs_code, None, Some(&mut vertex))?;
            let mut pixel = None;
            device.CreatePixelShader(&ps_code, None, Some(&mut pixel))?;

            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;

            let mut constants = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;

            Ok(Gfx {
                device,
                context,
                factory,
                vertex: vertex.unwrap(),
                pixel: pixel.unwrap(),
                sampler: sampler.unwrap(),
                blend: blend.unwrap(),
                constants: constants.unwrap(),
            })
        }
    }

    /// BGRA-Textur; mit Daten für Bilder, ohne für Videoframes.
    pub fn texture(&self, width: u32, height: u32, bgra: Option<&[u8]>) -> Result<Texture> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                ..Default::default()
            };
            let data = bgra.map(|pixels| D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr() as *const _,
                SysMemPitch: width * 4,
                SysMemSlicePitch: 0,
            });
            let mut texture = None;
            self.device.CreateTexture2D(&desc, data.as_ref().map(|d| d as *const _), Some(&mut texture))?;
            let texture = texture.unwrap();
            let mut view = None;
            self.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            Ok(Texture { texture, view: view.unwrap(), width, height })
        }
    }

    pub fn surface(&self, window: HWND, width: u32, height: u32) -> Result<Surface> {
        unsafe {
            let mut desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let chain = match self.factory.CreateSwapChainForHwnd(&self.device, window, &desc, None, None) {
                Ok(chain) => chain,
                Err(_) => {
                    desc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
                    desc.BufferCount = 1;
                    self.factory.CreateSwapChainForHwnd(&self.device, window, &desc, None, None)?
                }
            };
            let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut target = None;
            self.device.CreateRenderTargetView(&buffer, None, Some(&mut target))?;
            Ok(Surface { chain: Some(chain), target: target.unwrap(), width, height })
        }
    }

    pub fn constant_buffer(&self, size: usize) -> Result<ID3D11Buffer> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut buffer = None;
        unsafe { self.device.CreateBuffer(&desc, None, Some(&mut buffer))? };
        Ok(buffer.unwrap())
    }

    /// Zeichenfläche im Speicher, mit `read` auslesbar.
    pub fn offscreen(&self, width: u32, height: u32) -> Result<Surface> {
        let texture = self.texture(width, height, None)?;
        let mut target = None;
        unsafe { self.device.CreateRenderTargetView(&texture.texture, None, Some(&mut target))? };
        Ok(Surface { chain: None, target: target.unwrap(), width, height })
    }

    pub fn read(&self, surface: &Surface) -> Result<Vec<u8>> {
        unsafe {
            let source: ID3D11Texture2D = surface.target.GetResource()?.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut copy = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy = copy.unwrap();
            self.context.CopyResource(&copy, &source);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = surface.width as usize * 4;
            let mut out = Vec::with_capacity(row * surface.height as usize);
            for y in 0..surface.height as usize {
                out.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), row));
            }
            self.context.Unmap(&copy, 0);
            Ok(out)
        }
    }

    pub fn begin(&self, surface: &Surface) {
        unsafe {
            let viewport = D3D11_VIEWPORT {
                Width: surface.width as f32,
                Height: surface.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            };
            let c = &self.context;
            c.OMSetRenderTargets(Some(&[Some(surface.target.clone())]), None);
            c.ClearRenderTargetView(&surface.target, &[0.0, 0.0, 0.0, 1.0]);
            c.RSSetViewports(Some(&[viewport]));
        }
        self.bind();
    }

    /// Pipeline für Bilder einstellen.
    pub fn bind(&self) {
        unsafe {
            let c = &self.context;
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.PSSetShader(&self.pixel, None);
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            c.OMSetBlendState(&self.blend, None, u32::MAX);
        }
    }

    /// Textur bildfüllend zeichnen (zuschneiden statt verzerren).
    /// `margin` ist der Rand, um den vergrößert wird; `shift` (-1..1) wandert darin.
    pub fn draw(&self, surface: &Surface, view: &View, texture: &Texture, layer: bool, (mode, progress): (f32, f32), margin: f32, shift: [f32; 2]) {
        let target = view.aspect();
        let source = texture.width as f32 / texture.height as f32;
        let full = if source > target { [target / source, 1.0] } else { [1.0, source / target] };
        let uv_scale = full.map(|s| s * (1.0 - margin));
        // Bei Ebenen steht das Wichtige unten; Breitbildmonitore schneiden darum oben mehr ab.
        let anchor = [0.5, if layer { 0.85 } else { 0.5 }];
        let offset = |i: usize| (1.0 - full[i]) * anchor[i] + (1.0 + shift[i]) * margin * full[i] / 2.0;
        let constants = Constants {
            uv_scale: [uv_scale[0] * view.part[2], uv_scale[1] * view.part[3]],
            uv_offset: [offset(0) + uv_scale[0] * view.part[0], offset(1) + uv_scale[1] * view.part[1]],
            progress,
            mode,
            aspect: surface.width as f32 / surface.height as f32,
            layer: layer as u32 as f32,
        };
        unsafe {
            self.context.UpdateSubresource(&self.constants, 0, None, &constants as *const _ as *const _, 0, 0);
            self.context.PSSetShaderResources(0, Some(&[Some(texture.view.clone())]));
            self.context.Draw(3, 0);
        }
    }

    pub fn present(&self, surface: &Surface) -> Result<()> {
        unsafe {
            let result = surface.chain.as_ref().map_or(Ok(()), |c| c.Present(0, DXGI_PRESENT(0)).ok());
            self.context.PSSetShaderResources(0, Some(&[None]));
            result
        }
    }
}
