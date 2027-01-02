use crate::reference_image::Image;
use anyhow::{Context, Result, ensure};
use glam::{IVec2, Vec2, Vec3};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Tile {
    pub size: usize,
    pub color: Vec<[u8; 3]>,
    pub normal: Vec<[u8; 3]>,
    pub orm: Vec<[u8; 3]>,
    pub sheen: f32,
    pub sheen_roughness: f32,
    pub anisotropy: f32,
    pub fiber: Option<Fiber>,
    pub specular: f32,
    pub tile_mm: Vec2,
    pub specular_map: Vec<u8>,
    pub height: Vec<f32>,
}

#[derive(Deserialize, serde::Serialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Fiber {
    pub secondary: f32,
    pub backlight: f32,
    pub shift_deg: f32,
}

impl Fiber {
    pub(crate) fn check(self) -> Result<()> {
        ensure!(
            (0.0..=1.).contains(&self.secondary)
                && (0.0..=1.).contains(&self.backlight)
                && (-45.0..=45.).contains(&self.shift_deg),
            "fiber requires secondary and backlight in 0..1 and shift_deg in -45..45"
        );
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Finish {
    roughness: f32,
    metallic: f32,
    sheen: f32,
    sheen_roughness: f32,
    anisotropy: f32,
    fiber: Option<Fiber>,
    specular: f32,
}
impl Default for Finish {
    fn default() -> Self {
        Self {
            roughness: 0.65,
            metallic: 0.,
            sheen: 0.,
            sheen_roughness: 0.5,
            anisotropy: 0.,
            fiber: None,
            specular: 1.,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
pub struct Wear {
    pub seam_fading: f32,
    pub edge_abrasion: f32,
    pub dirt: f32,
    pub range_mm: f32,
    pub strain_fading: f32,
    pub contact_dirt: f32,
    pub crease_weight: f32,
    pub ao: f32,
    pub ao_radius_mm: f32,
    pub ao_samples: usize,
    pub ao_self: bool,
    pub ao_against: bool,
}
impl Default for Wear {
    fn default() -> Self {
        Self {
            seam_fading: 0.,
            edge_abrasion: 0.,
            dirt: 0.,
            range_mm: 2.,
            strain_fading: 0.,
            contact_dirt: 0.,
            crease_weight: 0.,
            ao: 0.,
            ao_radius_mm: 10.,
            ao_samples: 16,
            ao_self: true,
            ao_against: true,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pattern {
    Twill,
    Plain,
    Rib,
    Noise,
    Cells,
    Scratches,
    Grain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    pattern: Pattern,
    period_mm: f32,
    width_mm: Option<f32>,
    #[serde(default)]
    rotation_deg: f32,
    #[serde(default)]
    irregularity: f32,
    #[serde(default)]
    height_mm: f32,
    #[serde(default)]
    color: f32,
    #[serde(default)]
    roughness: f32,
    #[serde(default)]
    metallic: f32,
    #[serde(default)]
    specular: f32,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Maps {
    base_color: Option<PathBuf>,
    height: Option<PathBuf>,
    height_mm: f32,
    normal: Option<PathBuf>,
    roughness: Option<PathBuf>,
    metallic: Option<PathBuf>,
    specular: Option<PathBuf>,
    occlusion: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    tile_mm: Vec2,
    size: usize,
    #[serde(default)]
    seed: u32,
    #[serde(default)]
    layers: Vec<Layer>,
    #[serde(default)]
    finish: Finish,
    #[serde(default)]
    wear: Wear,
    #[serde(default)]
    maps: Maps,
}

struct Field<'a> {
    layer: &'a Layer,
    seed: u32,
    count: IVec2,
    turns: i32,
    width: f32,
}
impl<'a> Field<'a> {
    fn new(layer: &'a Layer, seed: u32, tile: Vec2) -> Result<Self> {
        let turns = (layer.rotation_deg / 90.).rem_euclid(4.);
        ensure!(
            turns.fract() == 0.,
            "layer rotation must be a multiple of 90 degrees for seamless tiling; use mapping.rotation_deg for other angles"
        );
        let turns = turns as i32;
        let tile = if turns % 2 == 1 {
            Vec2::new(tile.y, tile.x)
        } else {
            tile
        };
        let cycles = tile / layer.period_mm;
        let width = layer.width_mm.unwrap_or(layer.period_mm * 0.85) / layer.period_mm;
        ensure!(
            layer.period_mm > 0.
                && cycles.max_element() <= 65536.
                && width > 0.
                && width <= 1.
                && (0.0..=1.).contains(&layer.irregularity),
            "invalid period_mm, width_mm or irregularity"
        );
        ensure!(
            [
                layer.height_mm,
                layer.color,
                layer.roughness,
                layer.metallic,
                layer.specular
            ]
            .iter()
            .all(|v| v.abs() <= 10000.),
            "invalid layer amplitude"
        );
        let step = match layer.pattern {
            Pattern::Twill => 4.,
            Pattern::Plain => 2.,
            _ => 1.,
        };
        let count = ((cycles / step).round().max(Vec2::ONE) * step).as_ivec2();
        Ok(Self {
            layer,
            seed,
            count,
            turns,
            width,
        })
    }
    fn hash(&self, p: IVec2, channel: u32) -> f32 {
        let p = p.rem_euclid(self.count).as_uvec2();
        let mut a = self.seed
            ^ p.x.wrapping_mul(0x9e3779b9)
            ^ p.y.wrapping_mul(0x85ebca6b)
            ^ channel.wrapping_mul(0xc2b2ae35);
        a = (a ^ (a >> 16)).wrapping_mul(0x7feb352d);
        a = (a ^ (a >> 15)).wrapping_mul(0x846ca68b);
        ((a ^ (a >> 16)) >> 8) as f32 / 8388608. - 1.
    }
    fn noise(&self, p: Vec2) -> f32 {
        let k = p.floor().as_ivec2();
        let f = p - p.floor();
        let s = f * f * (3. - 2. * f);
        let row = |d| self.hash(k + d, 0) * (1. - s.x) + self.hash(k + d + IVec2::X, 0) * s.x;
        row(IVec2::ZERO) * (1. - s.y) + row(IVec2::Y) * s.y
    }
    fn sample(&self, uv: Vec2) -> f32 {
        let uv = match self.turns {
            1 => Vec2::new(-uv.y, uv.x),
            2 => -uv,
            3 => Vec2::new(uv.y, -uv.x),
            _ => uv,
        };
        let p = uv * self.count.as_vec2();
        let k = p.floor().as_ivec2();
        let f = p - p.floor() - 0.5;
        let jitter = self.layer.irregularity;
        let ridge = |x: f32| (1. - (2. * x / self.width).powi(2)).max(0.).sqrt();
        match self.layer.pattern {
            Pattern::Noise => self.noise(p),
            Pattern::Grain => {
                let n = self.hash(IVec2::new(0, k.y), 0);
                let t = f.y + 0.5;
                let v = n + (self.hash(IVec2::new(0, k.y + 1), 0) - n) * t * t * (3. - 2. * t);
                v * (1. - jitter) + jitter * self.noise(p)
            }
            Pattern::Cells => {
                let (mut a, mut b) = (f32::MAX, f32::MAX);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let d = IVec2::new(i, j);
                        let r = Vec2::new(self.hash(k + d, 1), self.hash(k + d, 2));
                        let dist = (f - d.as_vec2() - r * 0.46 * jitter).length_squared();
                        b = b.min(dist.max(a));
                        a = a.min(dist);
                    }
                }
                let t = (b.sqrt() - a.sqrt()) / self.width;
                0.23 - 1.23 * (-t * t).exp()
            }
            Pattern::Scratches => {
                let y = f.y - jitter * (0.31 * self.hash(k, 1) + 0.13 * f.x * self.hash(k, 2));
                let t = y / self.width;
                (-3. * t * t).exp()
                    * (1. - 4. * f.x * f.x).max(0.)
                    * (0.65 + 0.35 * self.hash(k, 0))
            }
            Pattern::Rib => 2. * ridge(f.x) * (1. - 0.25 * jitter * (1. + self.noise(p))) - 1.,
            Pattern::Twill | Pattern::Plain => {
                let warp = if matches!(self.layer.pattern, Pattern::Twill) {
                    (k.x - k.y).rem_euclid(4) < 2
                } else {
                    (k.x + k.y) % 2 == 0
                };
                let (x, y) = if warp { (f.x, f.y) } else { (f.y, f.x) };
                let top = ridge(x) * (1. - 0.98 * y * y);
                let under = ridge(y) * 0.59;
                (1.94 * top.max(under) - 1. + jitter * self.noise(p)).clamp(-1., 1.)
            }
        }
    }
}

pub(crate) fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
pub(crate) fn byte(v: f32) -> u8 {
    (255. * v.clamp(0., 1.)).round() as u8
}
pub(crate) fn srgb(v: f32) -> u8 {
    byte(if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    })
}
fn sample(img: &Image, uv: Vec2, color: bool) -> Vec3 {
    let dim = IVec2::new(img.width as i32, img.height as i32);
    let p = uv * dim.as_vec2() - 0.5;
    let f = p - p.floor();
    let get = |d: IVec2| {
        let k = (p.floor().as_ivec2() + d).rem_euclid(dim);
        let [r, g, b, _] = img.rgba[k.y as usize * img.width + k.x as usize];
        Vec3::from_array([r, g, b].map(|x| {
            let v = x as f32 / 255.;
            if color { linear(v) } else { v }
        }))
    };
    get(IVec2::ZERO)
        .lerp(get(IVec2::X), f.x)
        .lerp(get(IVec2::Y).lerp(get(IVec2::ONE), f.x), f.y)
}

impl Recipe {
    fn validated_fields(&self) -> Result<Vec<Field<'_>>> {
        let f = &self.finish;
        let n = self.size;
        let w = self.wear;
        if let Some(fiber) = f.fiber {
            fiber.check()?;
            ensure!(f.metallic == 0., "fiber requires zero metallic");
        }
        ensure!(
            n.is_power_of_two()
                && (16..=2048).contains(&n)
                && self.tile_mm.min_element() >= 0.001
                && self.tile_mm.max_element() <= 1e6,
            "invalid size or tile_mm"
        );
        ensure!(
            [
                f.roughness,
                f.metallic,
                f.sheen,
                f.sheen_roughness,
                f.anisotropy,
                f.specular,
                w.seam_fading,
                w.edge_abrasion,
                w.dirt,
                w.strain_fading,
                w.contact_dirt,
                w.crease_weight,
                w.ao
            ]
            .iter()
            .all(|v| (0.0..=1.).contains(v))
                && w.range_mm > 0.
                && w.range_mm.is_finite()
                && w.ao_radius_mm.is_finite()
                && w.ao_radius_mm > 0.
                && (4..=128).contains(&w.ao_samples)
                && (w.ao == 0. || w.ao_self || w.ao_against),
            "invalid finish or wear"
        );
        let maps = &self.maps;
        ensure!(
            maps.height.is_none() || (maps.height_mm > 0. && maps.height_mm <= 10000.),
            "imported height requires positive maps.height_mm"
        );
        self.layers
            .iter()
            .enumerate()
            .map(|(i, l)| Field::new(l, self.seed.wrapping_add(i as u32), self.tile_mm))
            .collect()
    }
    pub(crate) fn validate(&self) -> Result<()> {
        self.validated_fields().map(drop)
    }
    pub(crate) fn wear(&self) -> Wear {
        self.wear
    }
    pub(crate) fn dimensions(&self) -> (glam::Vec2, usize) {
        (self.tile_mm, self.size)
    }

    pub(crate) fn read(canonical: &Path) -> Result<Self> {
        serde_json::from_slice(&fs::read(canonical)?)
            .with_context(|| canonical.display().to_string())
    }

    pub(crate) fn images(&self, canonical: &Path) -> Vec<PathBuf> {
        let maps = &self.maps;
        let directory = canonical.parent().unwrap();
        [
            &maps.base_color,
            &maps.height,
            &maps.normal,
            &maps.roughness,
            &maps.metallic,
            &maps.specular,
            &maps.occlusion,
        ]
        .into_iter()
        .flatten()
        .map(|file| directory.join(file))
        .collect()
    }
}

pub struct Bake {
    pub tile: Tile,
    pub wear: Wear,
    pub tint_scale: f32,
    sources: Vec<PathBuf>,
}
pub fn bake(path: &Path) -> Result<Bake> {
    let path = path
        .canonicalize()
        .with_context(|| path.display().to_string())?;
    let recipe = Recipe::read(&path)?;
    bake_recipe(&path, recipe)
}

pub(crate) fn bake_recipe(path: &Path, r: Recipe) -> Result<Bake> {
    let fields = r.validated_fields()?;
    let f = &r.finish;
    let w = r.wear;
    let n = r.size;
    let mut sources = vec![path.to_owned()];
    let mut load = |file: Option<&Path>| -> Result<Option<Image>> {
        file.map(|p| {
            let p = path.parent().unwrap().join(p);
            let im = Image::read(&p)?;
            sources.push(p.canonicalize()?);
            Ok(im)
        })
        .transpose()
    };
    let maps = &r.maps;
    let base = load(maps.base_color.as_deref())?;
    let neutral = if base.is_none() && r.layers.iter().any(|l| l.color != 0.) {
        0.8
    } else {
        1.
    };
    let bump = load(maps.height.as_deref())?;
    let normal = load(maps.normal.as_deref())?;
    let rough = load(maps.roughness.as_deref())?;
    let metal = load(maps.metallic.as_deref())?;
    let spec = load(maps.specular.as_deref())?;
    let ao = load(maps.occlusion.as_deref())?;
    let varying = spec.is_some() || fields.iter().any(|l| l.layer.specular != 0.);
    let mut tile = Tile {
        size: n,
        tile_mm: r.tile_mm,
        sheen: f.sheen,
        sheen_roughness: f.sheen_roughness,
        anisotropy: f.anisotropy,
        fiber: f.fiber,
        specular: if varying { 1. } else { f.specular },
        ..Default::default()
    };
    let coord = |i: usize| (Vec2::new((i % n) as f32, (i / n) as f32) + 0.5) / n as f32;
    for i in 0..n * n {
        let uv = coord(i);
        let gray = |map: &Option<Image>, default| {
            map.as_ref().map_or(default, |im| sample(im, uv, false).x)
        };
        let mut rgb = base
            .as_ref()
            .map_or(Vec3::splat(neutral), |im| sample(im, uv, true));
        let mut h = gray(&bump, 0.) * maps.height_mm;
        let mut orm = Vec3::new(
            gray(&ao, 1.),
            gray(&rough, f.roughness),
            gray(&metal, f.metallic),
        );
        let mut s = gray(&spec, f.specular);
        for field in &fields {
            let k = field.sample(uv);
            let l = field.layer;
            rgb += Vec3::splat(k * l.color);
            h += k * l.height_mm;
            orm.y += k * l.roughness;
            orm.z += k * l.metallic;
            s += k * l.specular;
        }
        tile.color.push(rgb.to_array().map(srgb));
        tile.orm.push(orm.to_array().map(byte));
        tile.height.push(h);
        if varying {
            tile.specular_map.push(byte(s))
        }
    }
    let delta = r.tile_mm / n as f32;
    for i in 0..n * n {
        let h = |dx, dy| tile.height[((i / n + dy) % n) * n + (i % n + dx) % n];
        let dx = (h(n - 1, 0) - h(1, 0)) / (2. * delta.x);
        let dy = (h(0, n - 1) - h(0, 1)) / (2. * delta.y);
        let normal = normal
            .as_ref()
            .map_or(Vec3::Z, |im| sample(im, coord(i), false) * 2. - 1.);
        let z = normal.z.max(0.001);
        let v = Vec3::new(normal.x + dx * z, normal.y + dy * z, z).normalize();
        tile.normal.push((v * 0.5 + 0.5).to_array().map(byte));
    }
    Ok(Bake {
        tile,
        wear: w,
        tint_scale: 1. / neutral,
        sources,
    })
}

pub fn preview(recipe: &Path, output: &Path, maps: Option<&Path>) -> Result<Value> {
    let result = bake(recipe)?;
    let mut plan = crate::output::Plan {
        inputs: result.sources.clone(),
        outputs: vec![output.to_owned()],
    };
    if let Some(dir) = maps {
        plan.outputs.extend(
            [
                "base_color.png",
                "normal.png",
                "orm.png",
                "height.png",
                "specular.png",
            ]
            .map(|file| dir.join(file)),
        );
    }
    plan.check()?;
    let tile = &result.tile;
    let mut report = crate::swatch::evaluate(tile, output)?;
    let min = tile.height.iter().copied().fold(f32::INFINITY, f32::min);
    let max = tile
        .height
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    report["height_range_mm"] = json!([min, max]);
    if let Some(dir) = maps {
        fs::create_dir_all(dir)?;
        let save = |name: &str, rgb: Vec<[u8; 4]>| -> Result<()> {
            let p = dir.join(name);
            Image {
                width: tile.size,
                height: tile.size,
                rgba: rgb,
            }
            .save(&p)
        };
        for (file, values) in [
            ("base_color.png", &tile.color),
            ("normal.png", &tile.normal),
            ("orm.png", &tile.orm),
        ] {
            save(
                file,
                values.iter().map(|&[r, g, b]| [r, g, b, 255]).collect(),
            )?;
        }
        let gray = |v| [v, v, v, 255];
        save(
            "height.png",
            tile.height
                .iter()
                .map(|h| gray(byte((h - min) / (max - min).max(f32::EPSILON))))
                .collect(),
        )?;
        save(
            "specular.png",
            (0..tile.size * tile.size)
                .map(|i| {
                    gray(
                        tile.specular_map
                            .get(i)
                            .copied()
                            .unwrap_or(byte(tile.specular)),
                    )
                })
                .collect(),
        )?;
        report["maps"] = json!(dir);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn periods_repeat_on_both_axes() {
        for pattern in [
            "plain",
            "rib",
            "noise",
            "grain",
            "twill",
            "cells",
            "scratches",
        ] {
            let layer:Layer=serde_json::from_value(json!({"pattern":pattern,"period_mm":0.5,"width_mm":0.24,"irregularity":0.17,"rotation_deg":90})).unwrap();
            let field = Field::new(&layer, 91, Vec2::new(16., 24.)).unwrap();
            for i in 0..100 {
                let p = Vec2::new((i * 47 % 101) as f32, (i * 11 % 89) as f32) / 128.;
                assert_eq!(field.sample(p), field.sample(p + Vec2::X));
                assert_eq!(field.sample(p), field.sample(p + Vec2::Y));
            }
        }
    }

    #[test]
    fn png_inputs_and_relative_paths() {
        let d = std::env::temp_dir().join(format!("qw-import-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let file = d.join("recipe.json");
        let map = d.join("plate.png");
        Image {
            width: 1,
            height: 1,
            rgba: vec![[68, 130, 190, 255]],
        }
        .save(&map)
        .unwrap();
        fs::write(&file,json!({"size":16,"tile_mm":[2,3],"maps":{"base_color":"plate.png","roughness":"plate.png","metallic":"plate.png","height":"plate.png","height_mm":0.8,"specular":"plate.png"}}).to_string()).unwrap();
        let b = bake(&file).unwrap();
        assert_eq!(b.tile.color[0], [68, 130, 190]);
        assert_eq!(b.tile.orm[0], [255, 68, 68]);
        assert_eq!(b.tile.normal[0], [128, 128, 255]);
        assert_eq!(b.tile.specular_map[0], 68);
        assert!((b.tile.height[0] - 0.8 * 68. / 255.).abs() < 1e-6);
        assert!(preview(&file, &map, None).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}
