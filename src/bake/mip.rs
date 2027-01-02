use super::*;
use crate::material::{byte, linear, srgb};
use raster::Pixel;
use std::io::{BufWriter, Write};

#[derive(Default, Copy, Clone)]
pub(super) struct Texel {
    pub chart: u32,
    pub finish: [u8; 4],
    coverage: u32,
    pub channels: [[u8; 3]; 4],
}
impl Texel {
    pub(super) fn rgba(&self, map: usize) -> [u8; 4] {
        if map == 4 {
            let c = srgb(self.finish[1] as f32 / 255.);
            return [c, c, c, self.finish[0]];
        }
        let [r, g, b] = self.channels[map];
        [r, g, b, if map == 2 { self.finish[2] } else { 255 }]
    }
}
pub(super) struct Level {
    pub size: usize,
    pub texels: Vec<Texel>,
}
pub(super) fn decode(n: [u8; 3]) -> Vec3 {
    Vec3::from(n.map(|x| x as f32 / 127.5 - 1.))
}
pub(super) fn encode(n: Vec3) -> [u8; 3] {
    (n.normalize_or(Vec3::Z) * 0.5 + Vec3::splat(0.5))
        .to_array()
        .map(byte)
}
pub(super) fn taps(uv: Vec2, size: usize) -> [(usize, f32); 4] {
    let p = uv * size as f32 - Vec2::splat(0.5);
    let a = p.floor().as_ivec2();
    let f = p - p.floor();
    let at = |x: i32, y: i32| {
        y.rem_euclid(size as i32) as usize * size + x.rem_euclid(size as i32) as usize
    };
    [
        (at(a.x, a.y), (1. - f.x) * (1. - f.y)),
        (at(a.x + 1, a.y), f.x * (1. - f.y)),
        (at(a.x, a.y + 1), (1. - f.x) * f.y),
        (at(a.x + 1, a.y + 1), f.x * f.y),
    ]
}
pub(super) fn axial(axis: Vec2, strength: f32) -> Vec2 {
    let Vec2 { x, y } = axis.normalize_or_zero();
    Vec2::new(x * x - y * y, 2. * x * y) * strength
}
pub(super) fn flow(v: Vec2) -> [u8; 3] {
    let (s, c) = (v.y.atan2(v.x) * 0.5).sin_cos();
    [byte(c * 0.5 + 0.5), byte(s * 0.5 + 0.5), byte(v.length())]
}
pub(super) fn unpack(t: [u8; 3]) -> Vec2 {
    axial(decode(t).truncate(), t[2] as f32 / 255.)
}
fn combine(c: [Texel; 4]) -> Texel {
    let mut best = 0;
    let mut chart = 0;
    for t in &c {
        if t.chart == 0 {
            continue;
        }
        let score = c
            .iter()
            .filter(|v| v.chart == t.chart)
            .map(|v| v.coverage)
            .sum::<u32>();
        if chart == 0 || score > best {
            chart = t.chart;
            best = score;
        }
    }
    if chart == 0 {
        return Texel {
            channels: [[0; 3], [128, 128, 255], [0; 3], [255, 128, 0]],
            ..Default::default()
        };
    }
    let mut rgb = Vec3::ZERO;
    let mut normal = Vec3::ZERO;
    let mut orm = Vec3::ZERO;
    let mut finish = Vec3::ZERO;
    let mut direction = Vec2::ZERO;
    let mut weight = 0.;
    for t in c.iter().filter(|t| t.chart == chart) {
        let w = if best == 0 { 1. } else { t.coverage as f32 };
        rgb += Vec3::from(t.channels[0].map(|v| linear(v as f32 / 255.))) * w;
        normal += decode(t.channels[1]) * w;
        let mut properties = Vec3::from(t.channels[2].map(|v| v as f32 / 255.));
        properties.y = properties.y.powi(4);
        orm += properties * w;
        finish += Vec4::from(t.finish.map(|x| x as f32 / 255.)).truncate() * w;
        direction += unpack(t.channels[3]) * w;
        weight += w;
    }
    orm /= weight;
    let variance = (1. - (normal / weight).length()).clamp(0., 1.);
    orm.y = (orm.y + variance * 0.5).min(1.).sqrt().sqrt();
    Texel {
        finish: (finish / weight).extend(0.).to_array().map(byte),
        chart,
        coverage: best,
        channels: [
            (rgb / weight).to_array().map(srgb),
            encode(normal),
            orm.to_array().map(byte),
            flow(direction / weight),
        ],
    }
}
pub(super) fn chain(pixels: &[Pixel], size: usize) -> Vec<Level> {
    let mut levels = vec![Level {
        size,
        texels: pixels
            .iter()
            .enumerate()
            .map(|(i, p)| Texel {
                chart: p.chart,
                finish: p.finish,
                coverage: u32::from(p.chart != 0 && p.index as usize == i),
                channels: [
                    p.color,
                    if p.chart == 0 {
                        [128, 128, 255]
                    } else {
                        p.normal
                    },
                    p.orm,
                    p.flow,
                ],
            })
            .collect(),
    }];
    while levels.last().unwrap().size > 1 {
        let src = levels.last().unwrap();
        let size = src.size / 2;
        let texels = (0..size * size)
            .map(|k| {
                let i = 2 * (k / size * src.size + k % size);
                combine([i, i + 1, i + src.size, i + src.size + 1].map(|j| src.texels[j]))
            })
            .collect();
        levels.push(Level { size, texels });
    }
    for level in levels.iter_mut().skip(1) {
        filter_boundaries(level);
    }
    levels
}
fn filter_boundaries(l: &mut Level) {
    let size = l.size;
    for i in 0..l.texels.len() {
        let pixel = l.texels[i];
        if pixel.chart == 0 {
            continue;
        }
        let x = i % size;
        let y = i / size;
        let mut support = 0;
        let mut total = 0;
        for row in y.saturating_sub(1)..=(y + 1).min(size - 1) {
            for col in x.saturating_sub(1)..=(x + 1).min(size - 1) {
                let other = l.texels[row * size + col];
                if other.chart == 0 {
                    continue;
                }
                total += 1;
                support += usize::from(other.chart == pixel.chart);
            }
        }
        if support < total {
            let confidence = (support as f32 / total as f32).powi(2);
            l.texels[i].channels[1] = encode(Vec3::Z.lerp(decode(pixel.channels[1]), confidence));
        }
    }
}
pub(super) fn dds(path: &Path, levels: &[Level], map: usize) -> Result<()> {
    let mut file = BufWriter::new(fs::File::create_new(path)?);
    let size = levels[0].size as u32;
    let mut words = [0u32; 36];
    words[..7].copy_from_slice(&[124, 0x2100f, size, size, 4 * size, 0, levels.len() as u32]);
    words[18..21].copy_from_slice(&[32, 4, u32::from_le_bytes(*b"DX10")]);
    words[26] = 0x401008;
    words[31..].copy_from_slice(&[if map == 0 || map == 4 { 29 } else { 28 }, 3, 0, 1, 0]);
    file.write_all(b"DDS ")?;
    for w in words {
        file.write_all(&w.to_le_bytes())?;
    }
    for level in levels {
        for t in &level.texels {
            file.write_all(&t.rgba(map))?;
        }
    }
    file.flush()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unresolved_normals_add_roughness_without_crossing_charts() {
        let a = Texel {
            chart: 1,
            coverage: 1,
            channels: [
                [0; 3],
                encode(Vec3::Z + Vec3::X),
                [255, 65, 0],
                [255, 128, 0],
            ],
            finish: [99, 64, 120, 0],
        };
        let mut b = a;
        b.channels[1] = encode(Vec3::Z - Vec3::X);
        let flat = combine([a; 4]);
        let filtered = combine([a, b, a, b]);
        assert_eq!(flat.channels[2][1], 65);
        assert!(filtered.channels[2][1] > 130);
        assert_eq!(filtered.rgba(4)[3], 99);
        assert_eq!(filtered.rgba(2)[3], 120);
        b.chart = 2;
        assert_eq!(combine([a, b, a, b]).channels[2][1], 65);
    }
    #[test]
    fn opposing_axes_preserve_strength_and_crossing_axes_cancel() {
        let t = axial(Vec2::Y, 0.8);
        assert_eq!(t, axial(-Vec2::Y, 0.8));
        assert_eq!(flow(t + axial(Vec2::X, 0.8))[2], 0);
        assert!((unpack(flow(t)) - t).length() < 0.01);
    }
    #[test]
    fn competing_frames_reduce_normal_detail_at_boundaries() {
        let texel = Texel {
            chart: 1,
            finish: [0; 4],
            coverage: 1,
            channels: [[125; 3], encode(Vec3::X + Vec3::Z), [75; 3], [255, 128, 0]],
        };
        let mut level = Level {
            texels: vec![texel; 9],
            size: 3,
        };
        level.texels[0].chart = 2;
        filter_boundaries(&mut level);
        assert_eq!(level.texels[8].channels, texel.channels);
        assert!(decode(level.texels[0].channels[1]).z > 0.98);
        assert_eq!(level.texels[0].channels[0], texel.channels[0]);
    }
    #[test]
    fn mip_isolates_charts_and_ignores_padding() {
        let a = Texel {
            chart: 1,
            finish: [0; 4],
            coverage: 1,
            channels: [[8, 9, 10], [128, 128, 255], [1, 2, 3], [255, 128, 0]],
        };
        let b = Texel {
            chart: 2,
            channels: [[255; 3]; 4],
            ..a
        };
        let pad = Texel {
            coverage: 0,
            chart: 1,
            ..b
        };
        assert_eq!(combine([a, b, a, pad]).channels, a.channels);
        assert_eq!(combine([b, a, b, b]).chart, 2);
    }
}
