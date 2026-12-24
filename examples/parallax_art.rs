//! Zeichnet eigene Parallax-Hintergründe in den Farben der Omarchy-Themes.
//! `cargo run --release --example parallax_art -- <Wallpaper-Ordner>`
use image::{Rgba, RgbaImage};
use std::path::Path;

const W: u32 = 3840;
const H: u32 = 2160;

type Rgb = [f32; 3];

fn hex(v: u32) -> Rgb {
    [(v >> 16 & 255) as f32, (v >> 8 & 255) as f32, (v & 255) as f32]
}
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// Zufallszahl 0..1, fest zu den Eingaben.
fn rnd(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E3779B1) ^ (y as u32).wrapping_mul(0x85EBCA77) ^ seed.wrapping_mul(0xC2B2AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A2D39);
    ((h ^ (h >> 15)) & 0xFFFFFF) as f32 / 16777216.0
}
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (u, v) = (smooth(x - xi), smooth(y - yi));
    let (xi, yi) = (xi as i32, yi as i32);
    let top = rnd(xi, yi, seed) * (1.0 - u) + rnd(xi + 1, yi, seed) * u;
    let low = rnd(xi, yi + 1, seed) * (1.0 - u) + rnd(xi + 1, yi + 1, seed) * u;
    top * (1.0 - v) + low * v
}
fn fbm(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut size, mut total, mut f) = (0.0, 0.5, 0.0, 1.0);
    for o in 0..octaves {
        sum += size * noise(x * f, y * f, seed + o * 17);
        total += size;
        size *= 0.5;
        f *= 2.03;
    }
    sum / total
}

/// Farbe und Deckkraft je Pixel; feines Rauschen verhindert Farbstufen.
fn paint(f: impl Fn(f32, f32) -> (Rgb, f32)) -> RgbaImage {
    RgbaImage::from_fn(W, H, |x, y| {
        let (c, a) = f(x as f32, y as f32);
        if a <= 0.0 {
            // Farbe behalten, sonst entstehen beim Verkleinern dunkle Kanten.
            return Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 0]);
        }
        let d = rnd(x as i32, y as i32, 99);
        let q = |v: f32| (v + d).clamp(0.0, 255.0) as u8;
        Rgba([q(c[0]), q(c[1]), q(c[2]), (a.min(1.0) * 255.0 + 0.5) as u8])
    })
}

enum Extra {
    None,
    Stars,
    Aurora(u32, u32),
}

/// Himmel: Verlauf von oben nach unten, Mond oder Sonne mit Schein.
fn sky(stops: [u32; 3], orb: u32, at: (f32, f32), radius: f32, extra: Extra) -> RgbaImage {
    let [top, middle, low] = stops.map(hex);
    let orb = hex(orb);
    paint(|x, y| {
        let t = y / H as f32;
        let mut c = if t < 0.45 { mix(top, middle, smooth(t / 0.45)) } else { mix(middle, low, smooth((t - 0.45) / 0.35)) };
        match extra {
            Extra::None => {}
            Extra::Stars => {
                let (cx, cy) = ((x / 26.0).floor(), (y / 26.0).floor());
                let pick = rnd(cx as i32, cy as i32, 5);
                if pick > 0.965 {
                    let px = (cx + 0.2 + 0.6 * rnd(cx as i32, cy as i32, 6)) * 26.0;
                    let py = (cy + 0.2 + 0.6 * rnd(cx as i32, cy as i32, 7)) * 26.0;
                    let size = 1.0 + 2.2 * rnd(cx as i32, cy as i32, 8).powi(3);
                    let glow = (1.0 - ((x - px).hypot(y - py) - size).max(0.0) / 1.5).clamp(0.0, 1.0);
                    c = mix(c, [255.0; 3], glow * (1.0 - t * 1.7).max(0.0) * 0.9);
                }
            }
            Extra::Aurora(a, b) => {
                for (i, tone) in [a, b].into_iter().enumerate() {
                    let i = i as f32;
                    let line = 620.0 + i * 170.0 + 330.0 * (fbm(x / 900.0 + i * 9.0, 0.0, 3, 31) - 0.5) * 2.0;
                    let up = line - y;
                    let rays = 0.45 + 0.55 * fbm(x / 60.0 + i * 5.0, y / 1500.0, 3, 41);
                    let band = if up < 0.0 { (up / 45.0).exp() } else { (-up / 340.0).exp() };
                    c = mix(c, hex(tone), band * rays * 0.62 * smooth(fbm(x / 1300.0, i, 2, 77) * 2.0 - 0.3));
                }
            }
        }
        let d = (x - at.0 * W as f32).hypot(y - at.1 * H as f32);
        c = mix(c, orb, 0.55 * (-(d - radius).max(0.0) / (radius * 1.7)).exp());
        (mix(c, orb, radius - d + 0.5), 1.0)
    })
}

struct Ridge {
    base: f32,
    height: f32,
    width: f32,
    octaves: u32,
    /// Zackig (Gebirge) statt rund (Hügel, Dünen).
    sharp: bool,
    color: u32,
    /// Farbe, in der der Fuß im Dunst verschwindet.
    haze: u32,
    /// Baumhöhe, 0 = kahl.
    trees: f32,
    seed: u32,
}

fn ridge(r: Ridge) -> RgbaImage {
    let line = |x: f32| {
        let n = if r.sharp {
            let mut sum = 0.0;
            let (mut size, mut f) = (0.55, 1.0);
            for o in 0..r.octaves {
                sum += size * (1.0 - (2.0 * noise(x / r.width * f, 0.5, r.seed + o * 13) - 1.0).abs());
                size *= 0.47;
                f *= 2.1;
            }
            sum
        } else {
            fbm(x / r.width, 0.5, r.octaves, r.seed)
        };
        r.base * H as f32 - r.height * H as f32 * n
    };
    let lines: Vec<f32> = (0..W).map(|x| line(x as f32)).collect();
    // Bäume: Mitte, Fuß, Höhe, halbe Breite
    let mut trees: Vec<[f32; 4]> = Vec::new();
    if r.trees > 0.0 {
        let gap = r.trees * 0.2;
        for i in -2..(W as f32 / gap) as i32 + 2 {
            let x = (i as f32 + rnd(i, 1, r.seed)) * gap;
            let clump = fbm(x / (r.trees * 4.0), 3.0, 2, r.seed + 3);
            let size = r.trees * (0.35 + 0.5 * rnd(i, 2, r.seed) + 0.5 * clump);
            trees.push([x, line(x) + r.trees * 0.12, size, size * (0.17 + 0.05 * rnd(i, 3, r.seed))]);
        }
    }
    let mut cover: Vec<Vec<usize>> = vec![Vec::new(); W as usize];
    for (n, t) in trees.iter().enumerate() {
        for x in (t[0] - t[3] - 2.0).max(0.0) as usize..((t[0] + t[3] + 2.0).max(0.0) as usize).min(W as usize) {
            cover[x].push(n);
        }
    }
    let (color, haze) = (hex(r.color), hex(r.haze));
    paint(|x, y| {
        let top = lines[x as usize];
        let mut a = (y - top + 0.5).clamp(0.0, 1.0);
        for &n in &cover[x as usize] {
            let [cx, foot, size, half] = trees[n];
            let t = (y - (foot - size)) / size;
            if a < 1.0 && (0.0..1.0).contains(&t) {
                let tiers = 9.0;
                let tier = t * tiers;
                // Äste hängen: jede Etage beginnt schmal und endet breit.
                let sag = (x - cx).abs() / half * 0.35;
                let saw = (tier - sag).rem_euclid(1.0);
                let ragged = 0.85 + 0.3 * rnd(tier as i32, (x > cx) as i32, n as u32);
                let reach = half * (t * (0.5 + 0.5 * saw) * ragged).max(0.02);
                a = f32::max(a, (reach - (x - cx).abs() + 0.5).clamp(0.0, 1.0));
            }
        }
        let depth = (y - top).max(0.0);
        let c = mix(color, haze, smooth(depth / (H as f32 * 0.34)) * 0.85);
        (c, a)
    })
}

/// Übereinander liegende Wellenkämme mit hellem Schaumrand.
fn wave(base: f32, height: f32, width: f32, color: u32, foam: u32, seed: u32) -> RgbaImage {
    let phase = rnd(1, 2, seed) * 6.28;
    let line = |x: f32, k: f32| {
        let p = x / width + phase + k * 0.33;
        let crest = 1.0 - (p + 0.4 * p.sin()).sin().abs();
        base * H as f32 - height * H as f32 * (0.75 * crest + 0.5 * fbm(x / width / 1.7, k, 3, seed)) + k * 46.0
    };
    let bands: Vec<Vec<f32>> = (0..5).map(|k| (0..W).map(|x| line(x as f32, k as f32)).collect()).collect();
    let (color, foam) = (hex(color), hex(foam));
    paint(|x, y| {
        let at = x as usize;
        let mut c = mix(color, mix(color, [0.0; 3], 0.45), (y - bands[0][at]) / 900.0);
        for (k, band) in bands.iter().enumerate() {
            let thick = 9.0 - k as f32 * 1.6;
            let d = (y - band[at] - thick / 2.0).abs();
            c = mix(c, foam, (thick / 2.0 - d + 0.5).clamp(0.0, 1.0) * (0.95 - k as f32 * 0.2));
        }
        (c, (y - bands[0][at] + 0.5).clamp(0.0, 1.0))
    })
}

/// Skyline mit einzelnen beleuchteten Fenstern.
fn city(base: f32, height: f32, width: f32, color: u32, haze: u32, lights: [u32; 2], lit: f32, seed: u32) -> RgbaImage {
    // Links, rechts, Oberkante, Nummer
    let mut houses = Vec::new();
    let (mut x, mut n) = (-width, 0);
    while x < W as f32 {
        let w = (width * (0.6 + 0.8 * rnd(n, 1, seed))).round();
        let tall = 0.25 + 0.75 * rnd(n, 2, seed).powf(1.6) * (0.5 + fbm(x / 900.0, 1.0, 2, seed));
        houses.push([x, x + w, ((base - height * tall) * H as f32).round(), n as f32]);
        x += w + (rnd(n, 3, seed) * width * 0.12).round();
        n += 1;
    }
    let mut owner = vec![usize::MAX; W as usize];
    for (i, h) in houses.iter().enumerate() {
        for x in h[0].max(0.0) as usize..(h[1].max(0.0) as usize).min(W as usize) {
            owner[x] = i;
        }
    }
    let (color, haze) = (hex(color), hex(haze));
    let cell = (width / 9.0).round().max(8.0);
    paint(|x, y| {
        let Some(&[left, right, top, n]) = houses.get(owner[x as usize]) else {
            return (haze, if y > base * H as f32 { 1.0 } else { 0.0 });
        };
        let id = n as i32;
        let middle = ((left + right) / 2.0).round();
        let mast = rnd(id, 4, seed) > 0.66 && (x - middle).abs() < cell * 0.12 && y > top - cell * 6.0;
        if y < top && !mast {
            return (color, 0.0);
        }
        let mut c = mix(color, haze, smooth((y - top) / (H as f32 * 0.6)) * 0.8);
        let (ix, iy) = ((x - left) / cell, (y - top) / (cell * 1.5));
        let (fx, fy) = (ix.fract(), iy.fract());
        let inside = x - left > cell * 0.6 && right - x > cell * 0.6 && y - top > cell;
        if inside && (0.28..0.76).contains(&fx) && (0.25..0.7).contains(&fy) {
            let r = rnd(ix as i32 + id * 57, iy as i32, seed + 9);
            if r < lit {
                let tone = hex(lights[(rnd(ix as i32, iy as i32 + id * 31, seed + 11) > 0.8) as usize]);
                c = mix(c, tone, 0.45 + 0.5 * r / lit);
            }
        }
        (c, 1.0)
    })
}

fn save(root: &Path, theme: &str, name: &str, layers: Vec<RgbaImage>) {
    let dir = root.join(theme).join(format!("{name}.parallax"));
    std::fs::create_dir_all(&dir).expect("Ordner anlegen");
    for (i, layer) in layers.into_iter().enumerate() {
        layer.save(dir.join(format!("{:02}.png", i + 1))).expect("Ebene speichern");
    }
    println!("{theme}/{name}");
}

fn mountain(base: f32, height: f32, width: f32, color: u32, haze: u32, seed: u32) -> RgbaImage {
    ridge(Ridge { base, height, width, octaves: 7, sharp: true, color, haze, trees: 0.0, seed })
}
fn hill(base: f32, height: f32, width: f32, color: u32, haze: u32, trees: f32, seed: u32) -> RgbaImage {
    ridge(Ridge { base, height, width, octaves: 3, sharp: false, color, haze, trees, seed })
}

fn main() {
    let root = std::env::args().nth(1).expect("Aufruf: parallax_art <Wallpaper-Ordner>");
    let root = Path::new(&root);
    std::thread::scope(|s| {
        s.spawn(|| save(root, "tokyo-night", "neon-ridge", vec![
            sky([0x13141f, 0x2b2f55, 0xbb7ab8], 0xf7d9c4, (0.68, 0.33), 130.0, Extra::Stars),
            mountain(0.80, 0.40, 900.0, 0x54518a, 0xb07ab8, 11),
            mountain(0.88, 0.36, 760.0, 0x393b6b, 0x7d64a5, 23),
            hill(0.96, 0.26, 800.0, 0x24283f, 0x4c4778, 120.0, 37),
            hill(1.10, 0.24, 900.0, 0x10111a, 0x1a1b26, 330.0, 41),
        ]));
        s.spawn(|| save(root, "gruvbox", "amber-valley", vec![
            sky([0x5a3a2e, 0xc9693a, 0xf2c06b], 0xfbe3a8, (0.36, 0.46), 170.0, Extra::None),
            mountain(0.84, 0.34, 1000.0, 0xb8683f, 0xeab56a, 53),
            hill(0.86, 0.24, 700.0, 0x8a4b34, 0xd08a50, 60.0, 61),
            hill(0.98, 0.28, 760.0, 0x503229, 0x9a5a3a, 150.0, 67),
            hill(1.12, 0.26, 900.0, 0x1d1a19, 0x32261f, 380.0, 71),
        ]));
        s.spawn(|| save(root, "nord", "aurora-peaks", vec![
            sky([0x1b2230, 0x2b3a50, 0x5e81ac], 0xeceff4, (0.80, 0.17), 62.0, Extra::Aurora(0xa3be8c, 0x88c0d0)),
            mountain(0.86, 0.46, 1050.0, 0x47597a, 0x7392b5, 83),
            mountain(0.96, 0.40, 820.0, 0x36435c, 0x56708f, 97),
            hill(1.00, 0.22, 800.0, 0x232c3b, 0x3b4a61, 140.0, 101),
            hill(1.12, 0.24, 900.0, 0x11161e, 0x1c232e, 360.0, 103),
        ]));
        s.spawn(|| save(root, "everforest", "misty-pines", vec![
            sky([0x8fa39a, 0xb9c4ae, 0xdcdcbf], 0xf5efd2, (0.52, 0.30), 105.0, Extra::None),
            hill(0.72, 0.26, 900.0, 0x93a99b, 0xd2d6bb, 110.0, 113),
            hill(0.84, 0.28, 800.0, 0x6a8778, 0xb7c4ab, 190.0, 127),
            hill(0.97, 0.28, 760.0, 0x436153, 0x86a08a, 300.0, 131),
            hill(1.14, 0.26, 900.0, 0x1c2b26, 0x30443b, 520.0, 137),
        ]));
        s.spawn(|| save(root, "rose-pine", "quiet-dunes", vec![
            sky([0xd7c9dd, 0xf2d5cf, 0xfaf0e2], 0xfffaf0, (0.30, 0.36), 150.0, Extra::None),
            hill(0.80, 0.24, 1500.0, 0xe6bfb8, 0xf6e2d6, 0.0, 149),
            hill(0.90, 0.28, 1300.0, 0xd79f9f, 0xefcdc2, 0.0, 151),
            hill(1.02, 0.32, 1500.0, 0xa97a92, 0xdba9a6, 0.0, 157),
            hill(1.14, 0.30, 1700.0, 0x575279, 0x8a6a8b, 0.0, 163),
        ]));
        s.spawn(|| save(root, "kanagawa", "ink-waves", vec![
            sky([0xd9c9a3, 0xe6d9b8, 0xc8c093], 0xc34043, (0.70, 0.30), 210.0, Extra::None),
            mountain(0.78, 0.30, 1500.0, 0x727169, 0xc2b893, 173),
            wave(0.76, 0.10, 330.0, 0x7e9cd8, 0xdcd7ba, 179),
            wave(0.90, 0.14, 430.0, 0x2d4f67, 0xdcd7ba, 181),
            wave(1.06, 0.18, 560.0, 0x1f2a40, 0xdcd7ba, 191),
        ]));
        s.spawn(|| save(root, "hackerman", "night-grid", vec![
            sky([0x05060c, 0x0a1a20, 0x1d5a4c], 0xb8ffd0, (0.27, 0.24), 85.0, Extra::Stars),
            city(0.80, 0.42, 130.0, 0x123832, 0x1d5a4c, [0x4fb37a, 0x7cf8f7], 0.16, 193),
            city(0.92, 0.52, 200.0, 0x0c2424, 0x123f39, [0x82fb9c, 0x7cf8f7], 0.22, 197),
            city(1.04, 0.52, 310.0, 0x070f14, 0x0b1c1f, [0x82fb9c, 0xddf7ff], 0.17, 199),
        ]));
        s.spawn(|| save(root, "catppuccin", "lavender-city", vec![
            sky([0x1e1e2e, 0x594f80, 0xf5b5c8], 0xf9e2af, (0.62, 0.50), 190.0, Extra::Stars),
            city(0.84, 0.32, 120.0, 0x7d6a9e, 0xd9a0bd, [0xf9e2af, 0xf5c2e7], 0.14, 211),
            city(0.94, 0.42, 190.0, 0x463f66, 0x8a6f9e, [0xf9e2af, 0x89dceb], 0.20, 223),
            city(1.06, 0.48, 300.0, 0x1a1928, 0x312c48, [0xf9e2af, 0xfab387], 0.16, 227),
        ]));
    });
}
