use super::{Check, Rule};
use crate::{mesh::Frame, reference_image::Image, studio::Shot};
use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use serde::Deserialize;
use std::path::Path;

#[derive(schemars::JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Isolate {
    pub target: String,
    #[schemars(with = "[f32; 3]")]
    direction: Vec3,
    #[schemars(with = "Option<[f32; 3]>")]
    up: Option<Vec3>,
    #[schemars(with = "[f32; 3]")]
    center_mm: Vec3,
    span_mm: f32,
    angle_deg: Option<f32>,
    min_visible_px: Option<u32>,
}
const VIEWS: [&str; 3] = ["oblique_a", "direct", "oblique_b"];

impl Isolate {
    pub fn expand(&self, checks: &mut Vec<Check>) -> Result<()> {
        let angle = self.angle_deg.unwrap_or(52.);
        let min = self.min_visible_px.unwrap_or(32);
        ensure!(
            (5.0..=90.).contains(&angle) && min > 0 && !self.target.is_empty(),
            "invalid isolated review settings"
        );
        let frame = Frame {
            center: self.center_mm,
            span: self.span_mm,
        };
        let base = Shot::oriented("direct".into(), frame, self.direction, self.up)?;
        for (view, yaw) in VIEWS.into_iter().zip([-angle, 0., angle]) {
            let direction = Quat::from_axis_angle(base.up, yaw.to_radians()) * base.forward;
            let camera = Shot::oriented(view.into(), frame, direction, Some(base.up))?;
            checks.push(Check {
                name: view.into(),
                view: view.into(),
                region: None,
                lighting: None,
                center_mm: None,
                span_mm: None,
                track: false,
                intentional_material: false,
                isolate: Some((camera, self.target.clone())),
                rules: vec![Rule {
                    metric: "coverage.target_px".into(),
                    min: Some(min.into()),
                    max: None,
                    max_increase: None,
                    max_decrease: None,
                }],
            });
        }
        Ok(())
    }
}

pub fn sheet(out: &Path) -> Result<std::path::PathBuf> {
    let mut sheet = Image {
        width: 0,
        height: 0,
        rgba: Vec::new(),
    };
    for (col, view) in VIEWS.into_iter().enumerate() {
        let im = Image::read(&out.join(view).join("clay.png"))?;
        if col == 0 {
            sheet.width = im.width * VIEWS.len();
            sheet.height = im.height;
            sheet.rgba.resize(sheet.width * sheet.height, [0; 4]);
        }
        ensure!(
            sheet.width == im.width * VIEWS.len() && sheet.height == im.height,
            "inconsistent clay frames"
        );
        for (from, to) in im
            .rgba
            .chunks_exact(im.width)
            .zip(sheet.rgba.chunks_exact_mut(sheet.width))
        {
            to[col * im.width..(col + 1) * im.width].copy_from_slice(from);
        }
    }
    let file = out.join("isolated-clay.png");
    sheet.save(&file)?;
    Ok(file)
}
