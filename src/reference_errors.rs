use crate::{reference_camera::Camera, reference_raster::Sample, scene::Objects};
use glam::Vec2;
use serde_json::{Value, json};
use std::collections::{BinaryHeap, VecDeque};

fn neighbors(i: usize, w: usize, n: usize) -> impl Iterator<Item = usize> {
    [
        i.wrapping_sub(w),
        i + w,
        if i.is_multiple_of(w) { n } else { i - 1 },
        if (i + 1).is_multiple_of(w) { n } else { i + 1 },
    ]
    .into_iter()
    .filter(move |&j| j < n)
}

pub fn rank(
    model: &[Option<Sample>],
    reference: &[bool],
    ignore: &[bool],
    parts: &Objects,
    camera: &Camera,
    [x, y, w, _]: [usize; 4],
    limit: usize,
) -> Value {
    let n = model.len();
    let mut seen = vec![false; n];
    let mut roots = vec![u32::MAX; n];
    let mut top = BinaryHeap::new();
    let mut component = Vec::new();
    let mut queue = VecDeque::new();
    let xy = |i: usize| [x + i % w, y + i / w];
    for start in 0..n {
        if seen[start] || ignore[start] || reference[start] == model[start].is_some() {
            continue;
        }
        let grow = reference[start];
        let mut low = xy(start);
        let mut high = low;
        component.clear();
        component.push(start);
        seen[start] = true;
        let mut cursor = 0;
        while cursor < component.len() {
            let i = component[cursor];
            cursor += 1;
            for (k, p) in xy(i).into_iter().enumerate() {
                low[k] = low[k].min(p);
                high[k] = high[k].max(p);
            }
            for j in neighbors(i, w, n) {
                if ignore[j] {
                    continue;
                }
                if reference[j] && model[j].is_some() && roots[i] == u32::MAX {
                    roots[i] = j as u32;
                    queue.push_back(i);
                } else if !seen[j] && reference[j] == grow && model[j].is_some() != grow {
                    seen[j] = true;
                    component.push(j);
                }
            }
        }
        let mut pair = None;
        while let Some(i) = queue.pop_front() {
            for j in neighbors(i, w, n) {
                if ignore[j] {
                    continue;
                }
                if !reference[j] && model[j].is_none() {
                    pair = Some((i, roots[i] as usize));
                } else if roots[j] == u32::MAX && reference[j] == grow && model[j].is_some() != grow
                {
                    roots[j] = roots[i];
                    queue.push_back(j);
                }
            }
        }
        top.push(std::cmp::Reverse((component.len(), low, high, grow, pair)));
        if top.len() > limit {
            top.pop();
        }
    }
    let objects: Vec<_> = parts.iter().collect();
    let mut report = vec![];
    for std::cmp::Reverse((count, lo, hi, grow, pair)) in top.into_sorted_vec() {
        let mut entry = json!({"pixels":count,"kind":if grow{"missing"}else{"excess"},"rect":[lo[0],lo[1],hi[0]-lo[0]+1,hi[1]-lo[1]+1]});
        if let Some((outer, inner)) = pair {
            let (from, to) = if grow { (inner, outer) } else { (outer, inner) };
            let s = model[from].unwrap();
            let (name, mesh) = objects[s.object as usize];
            let p = mesh.p[s.vertex as usize];
            let [right, up, front] = camera.axes;
            let d = Vec2::new(
                (to % w) as f32 - (from % w) as f32,
                (to / w) as f32 - (from / w) as f32,
            );
            let scale = camera.scale
                * camera
                    .distance
                    .map_or(1., |distance| 1. - front.dot(p - camera.center) / distance);
            let delta = (right * d.x - up * d.y) * scale;
            entry["object"] = json!(name);
            entry["from_px"] = json!(xy(from));
            entry["to_px"] = json!(xy(to));
            entry["vertex"] = json!(s.vertex);
            entry["at_mm"] = json!(p);
            entry["delta_mm"] = json!(delta);
        }
        report.push(entry);
    }
    Value::Array(report)
}
