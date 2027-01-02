use crate::mesh::{Frame, View};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use glam::Vec3;
use serde::{Deserialize, Serialize, de};
use std::{collections::BTreeMap, fmt, path::Path};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(try_from = "Source")]
pub(crate) struct Light {
    pub direction: Vec3,
    pub color: Vec3,
    pub softness: f32,
    pub shadows: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Source {
    direction: Vec3,
    color: Vec3,
    intensity: f32,
    softness: f32,
    shadows: bool,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            direction: Vec3::ZERO,
            color: Vec3::ONE,
            intensity: 1.,
            softness: 1.,
            shadows: true,
        }
    }
}

fn rgb(color: Vec3) -> bool {
    color.is_finite() && color.min_element() >= 0.
}

impl TryFrom<Source> for Light {
    type Error = anyhow::Error;

    fn try_from(s: Source) -> Result<Self> {
        let color = s.color * s.intensity;
        ensure!(
            rgb(s.color) && s.intensity >= 0. && rgb(color),
            "light color and intensity must be nonnegative and finite"
        );
        ensure!(
            (0.0..=3.).contains(&s.softness),
            "light softness must be in [0,3]"
        );
        Ok(Self {
            direction: s
                .direction
                .try_normalize()
                .context("invalid light direction")?,
            color,
            softness: s.softness,
            shadows: s.shadows,
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Camera {
    pub name: String,
    pub center: Vec3,
    pub span: f32,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shot {
    center_mm: Vec3,
    span_mm: f32,
    direction: Vec3,
    up: Option<Vec3>,
}

impl Shot {
    pub(crate) fn oriented(
        name: String,
        frame: Frame,
        direction: Vec3,
        up: Option<Vec3>,
    ) -> Result<Camera> {
        Shot {
            center_mm: frame.center,
            span_mm: frame.span,
            direction,
            up,
        }
        .camera(name)
    }
    pub(crate) fn camera(self, name: String) -> Result<Camera> {
        ensure!(
            !name.is_empty()
                && name.trim() == name
                && !name.chars().any(char::is_control)
                && name != "sheet",
            "empty, invalid or reserved view name {name:?}"
        );
        let center = self.center_mm;
        let span = self.span_mm;
        ensure!(
            center.is_finite() && span.is_finite() && span > 0.,
            "invalid center_mm or span_mm for {name}"
        );
        let forward = self
            .direction
            .try_normalize()
            .with_context(|| format!("invalid direction for {name}"))?;
        let default_up = if forward.y.abs() > 0.999 {
            -Vec3::Z * forward.y.signum()
        } else {
            Vec3::Y
        };
        let guide = self
            .up
            .unwrap_or(default_up)
            .try_normalize()
            .with_context(|| format!("invalid up for {name}"))?;
        let right = guide.cross(forward);
        ensure!(
            right.length_squared() > 1e-10,
            "up is parallel to direction for {name}"
        );
        let right = right.normalize();
        Ok(Camera {
            name,
            center,
            span,
            right,
            up: forward.cross(right),
            forward,
        })
    }
}

#[derive(Clone, Debug, Default)]
struct Views(BTreeMap<String, Camera>);

impl<'de> Deserialize<'de> for Views {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Named;
        impl<'de> de::Visitor<'de> for Named {
            type Value = Views;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of named orthographic cameras")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Views, A::Error> {
                let mut views = Views::default();
                while let Some((name, shot)) = map.next_entry::<String, Shot>()? {
                    let camera = shot.camera(name.clone()).map_err(de::Error::custom)?;
                    if views.0.insert(name.clone(), camera).is_some() {
                        return Err(de::Error::custom(format!("duplicate view {name}")));
                    }
                }
                Ok(views)
            }
        }
        d.deserialize_map(Named)
    }
}

fn exposure() -> f32 {
    1.
}
fn shadow_size() -> u32 {
    8192
}
fn bias() -> f32 {
    0.28
}
fn normal_bias() -> f32 {
    0.32
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Studio {
    pub lights: Vec<Light>,
    #[serde(default)]
    pub sky: Vec3,
    #[serde(default)]
    pub ground: Vec3,
    #[serde(default)]
    pub background: Vec3,
    #[serde(default = "exposure")]
    pub exposure: f32,
    #[serde(default = "shadow_size")]
    pub shadow_size: u32,
    #[serde(default = "bias")]
    pub bias: f32,
    #[serde(default = "normal_bias")]
    pub normal_bias: f32,
    #[serde(default)]
    views: Views,
}

impl Studio {
    pub(crate) fn load(path: Option<&Path>) -> Result<Self> {
        if let Some(path) = path {
            let source = std::fs::read_to_string(path)
                .with_context(|| format!("reading lighting recipe {}", path.display()))?;
            Self::parse(&source).with_context(|| format!("lighting recipe {}", path.display()))
        } else {
            Self::parse(include_str!("../examples/lighting/studio.json"))
        }
    }

    fn parse(source: &str) -> Result<Self> {
        let s: Self = serde_json::from_str(source)?;
        ensure!(
            (1..=4).contains(&s.lights.len()),
            "lighting requires 1 to 4 directional lights"
        );
        ensure!(
            rgb(s.sky) && rgb(s.ground) && rgb(s.background),
            "sky, ground and background must be nonnegative finite linear RGB"
        );
        ensure!(
            s.exposure > 0. && s.exposure.is_finite(),
            "exposure must be positive and finite"
        );
        ensure!(
            s.shadow_size.is_power_of_two() && (256..=8192).contains(&s.shadow_size),
            "shadow_size must be a power of two from 256 to 8192"
        );
        ensure!(
            [s.bias, s.normal_bias]
                .iter()
                .all(|b| b.is_finite() && *b >= 0.),
            "shadow bias must be nonnegative and finite"
        );
        Ok(s)
    }

    fn camera(&self, name: &str, frame: Frame) -> Result<Camera> {
        if let Some(camera) = self.views.0.get(name) {
            return Ok(camera.clone());
        }
        let view = if name == "portrait" {
            View::Front
        } else {
            View::from_str(name, false).map_err(|_| anyhow::anyhow!("unknown camera {name:?}"))?
        };
        ensure!(view != View::Sheet, "sheet is a group of views");
        ensure!(
            frame.center.is_finite() && frame.span.is_finite() && frame.span > 0.,
            "invalid project camera frame"
        );
        let [right, up, forward] = view.axes();
        Ok(Camera {
            name: name.to_owned(),
            center: frame.center,
            span: frame.span,
            right,
            up,
            forward,
        })
    }

    pub(crate) fn cameras(&self, view: &str, frame: Frame) -> Result<Vec<Camera>> {
        if view == "sheet" {
            ["front", "three", "profile"]
                .into_iter()
                .map(|name| self.camera(name, frame))
                .collect()
        } else {
            Ok(vec![self.camera(view, frame)?])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FRAME: Frame = Frame {
        center: Vec3::X,
        span: 128.,
    };

    #[test]
    fn presets_load_linear_directional_sources() {
        let studio = Studio::load(None).unwrap();
        assert_eq!(studio.lights.len(), 4);
        assert_eq!(studio.lights[0].color.x, 2.82);
        assert!(
            studio.lights[0]
                .direction
                .abs_diff_eq(Vec3::new(-3.4, 4.6, 4.1).normalize(), 1e-6)
        );
        assert!(!studio.lights[3].shadows);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/lighting");
        for file in ["studio.json", "overcast.json", "low-key.json"] {
            let s = Studio::load(Some(&dir.join(file))).unwrap();
            assert_eq!((s.shadow_size, s.bias, s.normal_bias), (8192, 0.28, 0.32));
            assert!(s.lights.iter().all(|l| l.direction.is_normalized()));
        }
    }

    #[test]
    fn sheet_and_portrait_preserve_project_axes_and_frame() {
        let s = Studio::load(None).unwrap();
        let sheet = s.cameras("sheet", FRAME).unwrap();
        assert_eq!(
            sheet.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["front", "three", "profile"]
        );
        for (c, v) in sheet.iter().zip([View::Front, View::Three, View::Profile]) {
            assert_eq!([c.right, c.up, c.forward], v.axes());
            assert_eq!((c.center, c.span), (FRAME.center, FRAME.span));
        }
        let portrait = &s.cameras("portrait", FRAME).unwrap()[0];
        assert_eq!(portrait.forward, Vec3::Z);
        assert_eq!(portrait.span, FRAME.span);
        assert!(s.cameras("unknown", FRAME).is_err());
    }

    #[test]
    fn named_views_override_project_defaults_and_stay_orthonormal() {
        let s = Studio::parse(
            &json!({"lights":[{"direction":[1,1,1]}],"views":{
                "portrait":{"center_mm":[2,3,4],"span_mm":30,"direction":[1,2,3],"up":[1,1,0]},
                "front":{"center_mm":[0,0,0],"span_mm":60,"direction":[0,2,0]}
            }})
            .to_string(),
        )
        .unwrap();
        let c = &s.cameras("portrait", FRAME).unwrap()[0];
        assert_eq!(c.center, Vec3::new(2., 3., 4.));
        assert_eq!(c.span, 30.);
        assert!(c.right.is_normalized() && c.up.is_normalized() && c.forward.is_normalized());
        assert!(c.right.cross(c.up).abs_diff_eq(c.forward, 1e-6));
        let t = &s.cameras("sheet", FRAME).unwrap()[0];
        assert_eq!([t.right, t.up, t.forward], View::Top.axes());
    }

    #[test]
    fn invalid_lighting_and_ambiguous_cameras_are_rejected() {
        let light = json!({"direction":[1,0,0]});
        let recipe = json!({"lights":[light]});
        for (key, value) in [
            ("lights", json!([])),
            ("lights", json!(vec![light; 5])),
            ("lights", json!([{"direction":[0,0,0]}])),
            ("lights", json!([{"direction":[1,0,0],"intensity":-1}])),
            ("lights", json!([{"direction":[1,0,0],"softness":3.01}])),
            ("lights", json!([{"direction":[1,0,0],"shadow":true}])),
            ("sky", json!([-1, 1, 1])),
            ("exposure", json!(0)),
            ("shadow_size", json!(128)),
            ("shadow_size", json!(1000)),
            ("shadow_size", json!(16384)),
            ("normal_bias", json!(-1)),
            ("size", json!(2)),
            (
                "views",
                json!({"sheet":{"center_mm":[0,0,0],"span_mm":1,"direction":[0,0,1]}}),
            ),
            (
                "views",
                json!({"a":{"center_mm":[0,0,0],"span_mm":0,"direction":[0,0,1]}}),
            ),
            (
                "views",
                json!({"a":{"center_mm":[0,0,0],"span_mm":1,"direction":[1,1,1],"up":[2,2,2]}}),
            ),
        ] {
            let mut wrong = recipe.clone();
            wrong[key] = value;
            assert!(Studio::parse(&wrong.to_string()).is_err(), "{wrong}");
        }
        let shot = r#""test":{"center_mm":[0,0,0],"span_mm":1,"direction":[0,0,1]}"#;
        let duplicate =
            format!(r#"{{"lights":[{{"direction":[1,0,0]}}],"views":{{{shot},{shot}}}}}"#);
        assert!(Studio::parse(&duplicate).is_err());
    }
}
