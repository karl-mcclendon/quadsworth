use crate::material::Tile;
use anyhow::{Result, ensure};
use glam::{Vec2, Vec3};
use serde_json::{Value, json};
use std::{f32::consts::PI, path::Path};

const W: usize = 1536;
const H: usize = 864;
const DISTANCES: [f32; 3] = [0.0625, 0.25, 1.0];

#[derive(Clone, Copy, Default)]
struct Texel {
    rgb: Vec3,
    normal: Vec3,
    orm: Vec3,
    specular: f32,
}

fn linear(x: u8) -> f32 {
    let c = x as f32 / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(c: f32) -> u8 {
    let s = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    };
    (255. * s + 0.5) as u8
}

fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

impl Texel {
    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            rgb: self.rgb.lerp(other.rgb, t),
            normal: self.normal.lerp(other.normal, t),
            orm: self.orm.lerp(other.orm, t),
            specular: self.specular + t * (other.specular - self.specular),
        }
    }
    fn f0(self) -> Vec3 {
        Vec3::splat(0.04 * self.specular).lerp(self.rgb, self.orm.z)
    }
    fn roughness(self) -> f32 {
        let variance = (1. - self.normal.length_squared()).max(0.);
        (self.orm.y.powi(4) + 0.5 * variance).min(1.).sqrt().sqrt()
    }
}

struct Pyramid(Vec<Vec<Texel>>);

impl Pyramid {
    fn new(tile: &Tile) -> Self {
        let mut n = tile.size;
        let lut: [f32; 256] = std::array::from_fn(|i| linear(i as u8));
        let mut levels = vec![
            (0..n * n)
                .map(|i| Texel {
                    rgb: Vec3::from_array(tile.color[i].map(|v| lut[v as usize])),
                    normal: Vec3::from_array(tile.normal[i].map(|v| v as f32 / 127.5 - 1.))
                        .normalize_or(Vec3::Z),
                    orm: Vec3::from_array(tile.orm[i].map(|v| v as f32 / 255.)),
                    specular: tile.specular
                        * tile.specular_map.get(i).map_or(1., |v| *v as f32 / 255.),
                })
                .collect::<Vec<_>>(),
        ];
        while n > 1 {
            let prev = levels.last().unwrap();
            let mut next = Vec::with_capacity(n * n / 4);
            for y in (0..n * n).step_by(2 * n) {
                for j in (y..y + n).step_by(2) {
                    let pair = |i: usize| prev[i].mix(prev[i + 1], 0.5);
                    next.push(pair(j).mix(pair(j + n), 0.5));
                }
            }
            levels.push(next);
            n /= 2;
        }
        Self(levels)
    }

    fn sample(&self, uv: Vec2, lod: f32) -> Texel {
        let last = self.0.len() - 1;
        let lod = lod.clamp(0., last as f32);
        let bilinear = |level: usize| {
            let pixels = &self.0[level];
            let n = 1usize << (last - level);
            let p = uv * n as f32 - Vec2::splat(0.5);
            let b = p.floor();
            let f = p - b;
            let (x, y) = (
                (b.x as isize as usize) & (n - 1),
                (b.y as isize as usize) & (n - 1),
            );
            let row = |v: usize| pixels[v * n + x].mix(pixels[v * n + ((x + 1) & (n - 1))], f.x);
            row(y).mix(row((y + 1) & (n - 1)), f.y)
        };
        let i = lod as usize;
        let a = bilinear(i);
        if lod.fract() == 0. {
            a
        } else {
            a.mix(bilinear(i + 1), lod.fract())
        }
    }
}

fn schlick(f0: Vec3, cosine: f32) -> Vec3 {
    f0 + (Vec3::ONE - f0) * (1. - cosine.clamp(0., 1.)).powi(5)
}

fn shade(tile: &Tile, t: Texel, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    let local = |v: Vec3| Vec3::new(c * v.x - s * v.z, v.y, s * v.x + c * v.z);
    let n = t.normal.normalize_or(Vec3::Z);
    let v = local(Vec3::Z);
    let x = (Vec3::X - n.x * n).normalize_or(Vec3::Y);
    let y = n.cross(x);
    let nv = n.dot(v).max(0.001);
    let f0 = t.f0();
    let diffuse = t.rgb * (1. - t.orm.z);
    let a = t.roughness().powi(2);
    let ax = a + (1. - a) * tile.anisotropy.powi(2);
    let reflection = if tile.fiber.is_some() { 0.26 } else { 1. };
    let mut sum = t.orm.x * (diffuse * (0.19 + 0.07 * n.y) + 0.19 * reflection * schlick(f0, nv));
    let inv = 1. / tile.sheen_roughness.max(0.1).powi(2);
    let velvet = tile.sheen * t.rgb / t.rgb.max_element().max(0.05);
    let lights = [
        (
            Vec3::new(-0.66, 0.56, 0.5),
            Vec3::new(1., 0.965, 0.91) * 2.35,
            0.15,
        ),
        (
            Vec3::new(0.87, 0.12, 0.48),
            Vec3::new(0.80, 0.90, 1.) * 1.21,
            0.075,
        ),
        (
            Vec3::new(-0.4, 0.22, -0.89),
            Vec3::new(0.88, 0.94, 1.) * 1.55,
            0.14,
        ),
    ];
    for (dir, energy, radius) in lights {
        let l = local(dir.normalize());
        let nl = n.dot(l);
        let h = (v + l).normalize_or(Vec3::Z);
        let nh = n.dot(h).max(0.);
        if let Some(fiber) = tile.fiber {
            let axis = Vec3::Y.reject_from_normalized(n).normalize_or_zero();
            let width = 0.045 + 0.34 * a;
            let shift = fiber.shift_deg.to_radians();
            let lobe = |angle: f32, spread: f32| {
                let (s, c) = angle.sin_cos();
                let d = h.dot(c * axis + s * n) / spread;
                (-0.5 * d * d).exp() / spread
            };
            let pigment = Vec3::new(t.rgb.x.sqrt(), t.rgb.y.sqrt(), t.rgb.z.sqrt());
            let lobes = Vec3::splat(lobe(-shift, width))
                + pigment * fiber.secondary * lobe(1.6 * shift, 1.65 * width);
            let rim = (-nl).max(0.) * (1. - nv).powi(2) * (-v.dot(l)).max(0.);
            sum += energy
                * (nl.max(0.)
                    * (diffuse * (Vec3::ONE - f0) / PI + 0.014 * t.specular * lobes * nh.sqrt())
                    + fiber.backlight * rim * pigment / PI);
            continue;
        }
        if nl <= 0. {
            continue;
        }
        let f = schlick(f0, h.dot(v));
        let rx = ax.hypot(radius);
        let ry = a.hypot(radius);
        let m = (x.dot(h) / rx).powi(2) + (y.dot(h) / ry).powi(2) + nh * nh;
        let d = 1. / (PI * rx * ry * m.powi(2)).max(1e-6);
        let slope = |q: Vec3, cos: f32| {
            ((x.dot(q) * rx).powi(2) + (y.dot(q) * ry).powi(2) + cos * cos).sqrt()
        };
        let visibility = 0.5 / (nl * slope(v, nv) + nv * slope(l, nl)).max(1e-5);
        let sheen = velvet
            * ((2. + inv) * (1. - nh * nh).max(0.).powf(0.5 * inv)
                / (8. * PI * (nl + nv - nl * nv)));
        sum += energy * nl * (diffuse * (Vec3::ONE - f) / PI + f * d * visibility + sheen);
    }
    sum / (Vec3::ONE + sum * 0.55)
}

fn wrap(base: &[Texel], n: usize, vertical: bool) -> Value {
    let mut edge = Vec3::ZERO;
    let mut inside = Vec3::ZERO;
    for y in 0..n {
        let at = |x| {
            if vertical {
                base[x * n + y]
            } else {
                base[y * n + x]
            }
        };
        for x in 0..n {
            let (a, b) = (at(x), at((x + 1) % n));
            let diff = Vec3::new(
                a.rgb.distance_squared(b.rgb) / 3.,
                a.normal.distance_squared(b.normal),
                a.orm.distance_squared(b.orm) / 3.,
            );
            if x + 1 == n {
                edge += diff
            } else {
                inside += diff
            }
        }
    }
    let rms = |sum: Vec3, count: usize| (sum / count as f32).to_array().map(f32::sqrt);
    json!({"seam_rms":rms(edge,n),"interior_rms":rms(inside,n*(n-1))})
}

fn metrics(tile: &Tile, p: &Pyramid) -> Value {
    let base = &p.0[0];
    let n = tile.size;
    let mean = p.0.last().unwrap()[0];
    let mut f0 = 0.;
    let mut range = [1.0f32, 0.0f32];
    let mut slope = 0.;
    for t in base {
        f0 += luminance(t.f0()) as f64;
        range[0] = range[0].min(t.orm.y);
        range[1] = range[1].max(t.orm.y);
        slope += (t.normal.x * t.normal.x + t.normal.y * t.normal.y) as f64;
    }
    let count = base.len() as f64;
    let probes: Vec<_> = (0..2048)
        .map(|i| {
            let p = i as f64 + 0.5;
            Vec2::new(
                (p * 0.7548776662466927).fract() as f32,
                (p * 0.5698402909980532).fract() as f32,
            )
        })
        .collect();
    let angles = [0., 45., 75.].map(|degrees: f32| {
        let theta = degrees.to_radians();
        let view = Vec3::new(-theta.sin(), 0., theta.cos());
        let mut lit = 0.;
        let mut f = 0.;
        for &uv in &probes {
            let ix = (uv * n as f32).as_uvec2();
            let t = base[ix.y as usize * n + ix.x as usize];
            lit += luminance(shade(tile, t, theta));
            f += luminance(schlick(t.f0(), t.normal.dot(view)));
        }
        json!({
            "degrees":degrees,
            "studio_luma":lit/probes.len() as f32,
            "fresnel_estimate":f/probes.len() as f32
        })
    });
    let distances = DISTANCES.map(|mm| {
        let footprint = Vec2::splat(mm) / tile.tile_mm;
        let lod = (footprint.max_element() * n as f32)
            .log2()
            .clamp(0., n.ilog2() as f32);
        let delta = footprint * Vec2::new(0.371, 0.253);
        let mut raw = 0.;
        let mut filtered = 0.;
        let mut roughness = 0.;
        for &uv in &probes {
            let motion = |level| {
                let before = p.sample(uv, level);
                let after = p.sample(uv + delta, level);
                let lum = |t| luminance(shade(tile, t, 0.));
                ((lum(before) - lum(after)).powi(2), before.roughness())
            };
            let (energy, r) = motion(lod);
            raw += motion(0.).0;
            filtered += energy;
            roughness += r;
        }
        let len = probes.len() as f32;
        json!({"mm_per_pixel":mm,"texels_per_pixel":footprint*n as f32,"lod":lod,
            "filtered_roughness":roughness/len,"motion_rms_base":(raw/len).sqrt(),
            "motion_rms_filtered":(filtered/len).sqrt()})
    });
    json!({
        "surface":{"linear_luma":luminance(mean.rgb),"roughness_mean":mean.orm.y,"roughness_range":range,
                    "metalness_mean":mean.orm.z,"occlusion_mean":mean.orm.x,"f0_luma_mean":f0/count,
                    "normal_xy_rms":(slope/count).sqrt()},
        "angles":angles,
        "distances":distances,
        "wrap":{"channels":["linear_rgb","normal_vector","orm"],"u":wrap(base,n,false),"v":wrap(base,n,true)},
        "method":{
            "lighting":"CPU studio estimate with anisotropic GGX, broad lights, Charlie sheen and linear soft rolloff. Angles are degrees from the unperturbed normal. Schlick Fresnel approximates directional reflectance.",
            "filter":"Trilinear linear-light mips. Stored average normal length broadens GGX by estimated subpixel variance.",
            "motion":"Shimmer proxy. RMS change in studio luminance across 2048 UV probes shifted (0.371,0.253) pixels. Base uses bilinear level zero. Includes real contrast and phase effects.",
            "wrap":"RMS neighbor steps across opposite borders versus interior. High contrast can be intentional."
        }
    })
}

fn sheet(tile: &Tile, p: &Pyramid, path: &Path) -> Result<f32> {
    let mut pixels = vec![0u8; W * H * 3];
    pixels.as_chunks_mut::<3>().0.fill([22, 25, 31]);
    let macro_mm = tile.tile_mm.min_element() / 536.;
    let mut panel = |left: usize, top: usize, width: usize, height: usize, mm: f32, fold: bool| {
        let spacing = Vec2::splat(mm) / tile.tile_mm;
        let mut u = 0.;
        for x in 0..width {
            let phase = (x as f32 + 0.5) / width as f32;
            let angle = if fold {
                1.38 * (phase * PI * 3.5 - 1.26).sin()
            } else {
                0.
            };
            let du = spacing.x / angle.cos();
            let lod = (du.max(spacing.y) * tile.size as f32).log2();
            for y in 0..height {
                let uv = Vec2::new(u + 0.5 * du, (y as f32 + 0.5) * spacing.y);
                let c = shade(tile, p.sample(uv, lod), angle);
                let i = ((y + top) * W + x + left) * 3;
                pixels[i..i + 3].copy_from_slice(&c.to_array().map(encode));
            }
            u += du;
        }
    };
    panel(12, 12, 536, 536, macro_mm, false);
    panel(560, 12, 964, 536, macro_mm * 2., true);
    for (i, mm) in DISTANCES.into_iter().enumerate() {
        panel(12 + 508 * i, 560, 496, 292, mm, false)
    }
    let mut data = Vec::new();
    let mut png = png::Encoder::new(&mut data, W as u32, H as u32);
    png.set_color(png::ColorType::Rgb);
    png.set_compression(png::Compression::Fast);
    let mut writer = png.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    std::fs::write(path, data)?;
    Ok(macro_mm)
}

pub fn evaluate(tile: &Tile, path: &Path) -> Result<Value> {
    let n = tile.size;
    ensure!(
        n.is_power_of_two() && (2..=2048).contains(&n),
        "invalid swatch dimensions"
    );
    ensure!(
        tile.color.len() == n * n
            && tile.normal.len() == n * n
            && tile.orm.len() == n * n
            && (tile.specular_map.is_empty() || tile.specular_map.len() == n * n),
        "incomplete material maps"
    );
    ensure!(
        tile.tile_mm.is_finite() && tile.tile_mm.min_element() > 0.,
        "invalid tile scale"
    );
    let p = Pyramid::new(tile);
    let mut report = metrics(tile, &p);
    let macro_mm = sheet(tile, &p, path)?;
    report["preview"] = json!(path);
    report["resolution_px"] = json!([W, H]);
    report["tile_mm"] = json!(tile.tile_mm);
    report["layout"] = json!({"top":["macro","curved grazing"],"macro_mm_per_pixel":macro_mm,
        "bottom_mm_per_pixel":DISTANCES});
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_mips_preserve_linear_mean_and_dampen_shimmer() {
        let n = 64;
        let mut tile = Tile {
            size: n,
            tile_mm: Vec2::splat(4.),
            specular: 1.,
            color: (0..n * n)
                .map(|i| [if i % 2 == 0 { 255 } else { 0 }; 3])
                .collect(),
            normal: (0..n * n)
                .map(|i| [if i % 2 == 0 { 204 } else { 51 }, 128, 230])
                .collect(),
            orm: vec![[255, 51, 0]; n * n],
            ..Default::default()
        };
        let p = Pyramid::new(&tile);
        let uv = Vec2::new(-0.125, 0.625);
        assert_eq!(p.sample(uv, 0.).rgb, p.sample(uv + Vec2::ONE, 0.).rgb);
        let avg = p.sample(uv, 3.);
        assert!((avg.rgb.x - 0.5).abs() < 1e-5);
        assert!(avg.roughness() > 0.5);
        let report = metrics(&tile, &p);
        let d = &report["distances"][1];
        assert!(d["motion_rms_base"].as_f64().unwrap() > 0.01);
        assert!(d["motion_rms_filtered"].as_f64().unwrap() < 1e-5);
        tile.color.fill([128; 3]);
        tile.specular_map = vec![128; n * n];
        tile.normal.fill([128, 128, 255]);
        let report = metrics(&tile, &Pyramid::new(&tile));
        assert_eq!(report["wrap"]["u"]["seam_rms"][0], 0.);
        assert!(
            (report["surface"]["f0_luma_mean"].as_f64().unwrap() - 0.04 * 128. / 255.).abs() < 1e-6
        );
        for row in tile.color.chunks_exact_mut(n) {
            row[0] = [255; 3];
        }
        let p = Pyramid::new(&tile);
        let u = wrap(&p.0[0], n, false);
        let v = wrap(&p.0[0], n, true);
        assert!(u["seam_rms"][0].as_f64().unwrap() > u["interior_rms"][0].as_f64().unwrap());
        assert_eq!(v["seam_rms"][0], 0.);
    }
}
