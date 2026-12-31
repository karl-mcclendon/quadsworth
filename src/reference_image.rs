use anyhow::{Context, Result, ensure};
use png::{BitDepth, ColorType};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

#[derive(Clone)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[u8; 4]>,
}

fn area(width: usize, height: usize) -> Result<usize> {
    ensure!(
        (1..=32768).contains(&width)
            && (1..=32768).contains(&height)
            && width * height <= 32 * 1024 * 1024,
        "image size {width} x {height} outside limits (32768 per side, 32 Mi pixels)"
    );
    Ok(width * height)
}

impl Image {
    fn check(&self) -> Result<()> {
        ensure!(
            self.rgba.len() == area(self.width, self.height)?,
            "image dimensions do not match pixel count"
        );
        Ok(())
    }

    pub fn read(path: &Path) -> Result<Self> {
        let input = File::open(path).with_context(|| path.display().to_string())?;
        let mut decoder = png::Decoder::new(BufReader::new(input));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let header = decoder.read_header_info()?;
        let width = header.width as usize;
        let height = header.height as usize;
        let count = area(width, height)?;
        let mut reader = decoder.read_info()?;
        ensure!(
            reader.info().animation_control.is_none(),
            "expected a static PNG"
        );
        let len = reader
            .output_buffer_size()
            .context("PNG dimensions overflow")?;
        ensure!(len <= count * 4, "unexpected PNG channel count");
        let mut raw = vec![0; len];
        let frame = reader.next_frame(&mut raw)?;
        reader.finish()?;
        let channels = frame.color_type.samples();
        ensure!(
            frame.bit_depth == BitDepth::Eight
                && frame.color_type != ColorType::Indexed
                && frame.buffer_size() == count * channels,
            "unexpected decoded PNG format"
        );
        let rgba = raw
            .chunks_exact(channels)
            .map(|v| match *v {
                [g] => [g, g, g, 255],
                [g, a] => [g, g, g, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => unreachable!(),
            })
            .collect();
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.check()?;
        let mut output =
            BufWriter::new(File::create(path).with_context(|| path.display().to_string())?);
        let mut encoder = png::Encoder::new(&mut output, self.width as u32, self.height as u32);
        encoder.set_color(ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(bytemuck::cast_slice(&self.rgba))?;
        writer.finish()?;
        output.flush()?;
        Ok(())
    }

    pub fn crop(&self, [x, y, width, height]: [usize; 4]) -> Result<Self> {
        self.check()?;
        let count = area(width, height)?;
        ensure!(
            x <= self.width
                && y <= self.height
                && width <= self.width - x
                && height <= self.height - y,
            "crop falls outside {} x {} image",
            self.width,
            self.height
        );
        let mut rgba = Vec::with_capacity(count);
        for row in y..y + height {
            let start = row * self.width + x;
            rgba.extend_from_slice(&self.rgba[start..start + width]);
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    pub fn foreground(&self, threshold: u8) -> Result<Vec<bool>> {
        self.check()?;
        let w = self.width;
        let h = self.height;
        let border = (0..w)
            .chain(w * h - w..w * h)
            .chain((1..h - 1).flat_map(|y| [y * w, (y + 1) * w - 1]));
        let mut histogram = [[0_usize; 256]; 4];
        let mut total = 0;
        for index in border.clone() {
            total += 1;
            for (bins, value) in histogram.iter_mut().zip(self.rgba[index]) {
                bins[value as usize] += 1;
            }
        }
        let background = histogram.map(|bins| {
            let mut count = 0;
            bins.into_iter()
                .position(|n| {
                    count += n;
                    count > total / 2
                })
                .unwrap() as u8
        });
        if background[3] < 128 {
            return Ok(self.rgba.iter().map(|p| p[3] > threshold).collect());
        }
        let mut filled = vec![true; self.rgba.len()];
        let mut queue = VecDeque::new();
        let visit = |i: usize, filled: &mut [bool], queue: &mut VecDeque<usize>| {
            if !filled[i] {
                return;
            }
            let p = self.rgba[i];
            if (0..3).all(|c| {
                u16::from(p[c].abs_diff(background[c])) * u16::from(p[3])
                    <= u16::from(threshold) * 255
            }) {
                filled[i] = false;
                queue.push_back(i);
            }
        };
        for i in border {
            visit(i, &mut filled, &mut queue);
        }
        while let Some(i) = queue.pop_front() {
            if i >= w {
                visit(i - w, &mut filled, &mut queue);
            }
            if i + w < w * h {
                visit(i + w, &mut filled, &mut queue);
            }
            if !i.is_multiple_of(w) {
                visit(i - 1, &mut filled, &mut queue);
            }
            if i % w != w - 1 {
                visit(i + 1, &mut filled, &mut queue);
            }
        }
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_normalization_and_roundtrip() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("qw-images-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("sample.png");
        for (color, depth, bytes, expected) in [
            (
                ColorType::Indexed,
                BitDepth::One,
                vec![0],
                [10, 20, 30, 120],
            ),
            (ColorType::Grayscale, BitDepth::One, vec![128], [255; 4]),
            (
                ColorType::GrayscaleAlpha,
                BitDepth::Eight,
                vec![25, 192],
                [25, 25, 25, 192],
            ),
            (
                ColorType::Rgb,
                BitDepth::Eight,
                vec![11, 22, 33],
                [11, 22, 33, 255],
            ),
            (
                ColorType::Rgba,
                BitDepth::Sixteen,
                vec![1, 255, 2, 255, 3, 255, 4, 255],
                [1, 2, 3, 4],
            ),
        ] {
            let mut encoder = png::Encoder::new(File::create(&path)?, 1, 1);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if color == ColorType::Indexed {
                encoder.set_palette(vec![10, 20, 30, 40, 50, 60]);
                encoder.set_trns(vec![120]);
            }
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&bytes)?;
            writer.finish()?;
            let image = Image::read(&path)?;
            assert_eq!(image.rgba, [expected]);
            image.save(&path)?;
            assert_eq!(Image::read(&path)?.rgba, [expected]);
        }
        std::fs::write(&path, b"incomplete")?;
        assert!(Image::read(&path).is_err());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn crop_bounds_and_silhouette_masks() -> Result<()> {
        let mut image = Image {
            width: 7,
            height: 7,
            rgba: vec![[230, 221, 200, 255]; 49],
        };
        for p in &mut image.rgba[7..14] {
            *p = [214, 214, 210, 255];
        }
        for i in [16, 17, 18, 23, 25, 30, 31, 32] {
            image.rgba[i] = [10, 30, 50, 255];
        }
        let mask = image.foreground(40)?;
        assert_eq!(mask.iter().filter(|&&v| v).count(), 9);
        assert!(mask[24]);
        assert_eq!(
            image.crop([1, 1, 2, 2])?.rgba,
            [image.rgba[8], image.rgba[9], image.rgba[15], image.rgba[16]]
        );
        assert!(image.crop([0, 0, 0, 7]).is_err());
        assert!(image.crop([usize::MAX, 0, 2, 2]).is_err());
        assert!(image.crop([6, 6, 2, 2]).is_err());
        for p in &mut image.rgba {
            if p[0] != 10 {
                p[3] = 0;
            }
        }
        image.rgba[0] = [255, 255, 255, 39];
        let alpha = image.foreground(40)?;
        assert_eq!(alpha.iter().filter(|&&v| v).count(), 8);
        assert!(!alpha[24]);
        image.rgba.pop();
        assert!(image.foreground(40).is_err());
        assert!(area(32768, 32768).is_err());
        Ok(())
    }
}
