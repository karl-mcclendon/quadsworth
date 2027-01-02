use super::*;

pub(super) struct Row {
    pub jac: Vec<DVec3>,
    pub error: f64,
}
#[derive(Default)]
pub(super) struct State {
    pub rows: Vec<Row>,
    pub results: Vec<Value>,
    pub unmet: usize,
    pub penetrating: bool,
    pub missing: usize,
}
impl State {
    fn cost(&self) -> f64 {
        self.rows.iter().map(|r| r.error * r.error).sum()
    }
    fn gradient(&self, index: usize) -> DVec3 {
        self.rows.iter().map(|r| r.jac[index] * r.error).sum()
    }
    fn norm(&self, index: usize) -> f64 {
        self.rows
            .iter()
            .map(|r| r.jac[index].length_squared())
            .sum()
    }
    fn step(&mut self, active: &[usize], x: &mut [DVec3], limit: f64) {
        for _ in 0..32 {
            let mut change: f64 = 0.;
            for &i in active {
                let denom = self.norm(i) + 1e-8;
                let next =
                    (x[i] + (self.gradient(i) - x[i] * 1e-8) / denom).clamp_length_max(limit);
                let delta = next - x[i];
                x[i] = next;
                for row in &mut self.rows {
                    row.error -= row.jac[i].dot(delta)
                }
                change = change.max(delta.length());
            }
            if change < 1e-6 {
                break;
            }
        }
    }
}
pub(super) fn solve(plan: &Plan, frames: &[Frame], count: usize) -> Vec<DVec3> {
    let mut x = vec![DVec3::ZERO; count];
    let mut active = vec![];
    let mut state = evaluate(frames, &x);
    for _ in 0..plan.max_fields.min(count) {
        if state.missing > 0 || state.unmet == 0 {
            break;
        }
        let rank = |i| state.gradient(i).length_squared() / (state.norm(i) + 1e-8);
        let Some(index) = (0..count)
            .filter(|i| !active.contains(i))
            .max_by(|&a, &b| rank(a).total_cmp(&rank(b)))
        else {
            break;
        };
        if rank(index) < 1e-16 {
            break;
        }
        active.push(index);
        for _ in 0..24 {
            let cost = state.cost();
            let mut trial = x.clone();
            state.step(&active, &mut trial, plan.max_delta_mm);
            let mut improved = false;
            for _ in 0..10 {
                let next = evaluate(frames, &trial);
                if next.missing == 0 && (next.cost() < cost - 1e-14 || next.unmet == 0) {
                    state = next;
                    x = trial;
                    improved = true;
                    break;
                }
                for (v, &start) in trial.iter_mut().zip(&x) {
                    *v = (*v + start) * 0.5
                }
            }
            if !improved {
                state = evaluate(frames, &x);
                break;
            }
            if state.unmet == 0 {
                break;
            }
        }
    }
    if state.unmet == 0 {
        active.sort_by(|&i, &j| x[i].length_squared().total_cmp(&x[j].length_squared()));
        for &i in &active {
            let saved = x[i];
            x[i] = DVec3::ZERO;
            if evaluate(frames, &x).unmet != 0 {
                x[i] = saved
            }
        }
    }
    x
}
