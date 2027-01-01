//! Port of `backend/internal/execution-engine/concept-space/v1/prototype.go`.

use crate::*;
use th_core::Ctx;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

// Prototype grid: a concept's visual identity is a small normalized patch of
// raw pixels (learned from confirmed experience), matched by normalized
// cross-correlation. No OCR is involved: the pattern of a label is just
// pixels.
pub const PROTO_W: i32 = 32;
pub const PROTO_H: i32 = 12;
pub const PROTO_NCC_FLOOR: f64 = 0.55;
pub const PROTO_NCC_SPAN: f64 = 0.4;
pub const MAX_PROTOTYPES: usize = 3;

/// Prototype is a learned pixel pattern of a concept.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prototype {
    pub concept_id: String,
    pub prober_id: String,
    pub data: Vec<f32>,
    pub created_at: DateTime<Utc>,
    pub hits: i32,
    pub misses: i32,
}

impl Pixels {
    /// Samples the colors of a rect into a w×h grid of cells, three channels
    /// per cell (red, green, blue), so a blue icon and a dark icon of the same
    /// shape are different patterns.
    pub fn sample_grid(&self, r: Rect, w: i32, h: i32) -> Vec<f32> {
        let (sw, sh) = self.size();
        let r = r.clamp(sw, sh);
        let mut out = vec![0.0f32; (w * h * 3) as usize];
        if r.area() == 0 {
            return out;
        }
        for cy in 0..h {
            let y0 = r.y0 + cy * r.h() / h;
            let y1 = r.y0 + (cy + 1) * r.h() / h;
            for cx in 0..w {
                let x0 = r.x0 + cx * r.w() / w;
                let x1 = r.x0 + (cx + 1) * r.w() / w;
                let (mut sum_r, mut sum_g, mut sum_b) = (0.0f64, 0.0f64, 0.0f64);
                let mut n = 0i32;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let c = self.at(x, y);
                        sum_r += c.r as f64;
                        sum_g += c.g as f64;
                        sum_b += c.b as f64;
                        n += 1;
                    }
                }
                if n == 0 {
                    continue;
                }
                let i = ((cy * w + cx) * 3) as usize;
                out[i] = (sum_r / n as f64 / 255.0) as f32;
                out[i + 1] = (sum_g / n as f64 / 255.0) as f32;
                out[i + 2] = (sum_b / n as f64 / 255.0) as f32;
            }
        }
        out
    }
}

/// Centers and scales a vector (zero mean, unit variance).
pub fn normalize(v: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; v.len()];
    if v.is_empty() {
        return out;
    }
    let mut mean = 0.0f64;
    for x in v {
        mean += *x as f64;
    }
    mean /= v.len() as f64;
    let mut var_sum = 0.0f64;
    for (i, x) in v.iter().enumerate() {
        let d = *x as f64 - mean;
        var_sum += d * d;
        out[i] = d as f32;
    }
    let std = sqrt(var_sum / v.len() as f64);
    if std < 1e-6 {
        return out;
    }
    for x in out.iter_mut() {
        *x /= std as f32;
    }
    out
}

/// Square root by Newton's method (the Go helper `sqrt`).
pub fn sqrt(v: f64) -> f64 {
    if v <= 0.0 {
        return 0.0;
    }
    let mut x = v;
    for _ in 0..40 {
        x = (x + v / x) / 2.0;
    }
    x
}

/// The normalized cross-correlation of two vectors.
pub fn ncc(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0; // includes prototypes stored in an older format
    }
    let mut ma = 0.0f64;
    let mut mb = 0.0f64;
    for i in 0..a.len() {
        ma += a[i] as f64;
        mb += b[i] as f64;
    }
    ma /= a.len() as f64;
    mb /= b.len() as f64;
    let (mut cov, mut va, mut vb) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..a.len() {
        let da = a[i] as f64 - ma;
        let db = b[i] as f64 - mb;
        cov += da * db;
        va += da * da;
        vb += db * db;
    }
    if va <= 1e-9 || vb <= 1e-9 {
        return 0.0;
    }
    cov / sqrt(va * vb)
}

impl Space {
    /// Learns the pixel pattern of a confirmed instance region. It reports
    /// whether a new pattern was added (a near-identical one is not
    /// duplicated).
    pub fn capture_prototype(&self, concept_id: &str, px: &Pixels, rect: Rect) -> anyhow::Result<bool> {
        let data = normalize(&px.sample_grid(rect, PROTO_W, PROTO_H));
        let pt = Prototype {
            concept_id: concept_id.to_string(),
            prober_id: "pixel.prototype".into(),
            data,
            created_at: Utc::now(),
            ..Default::default()
        };
        let (list, env) = {
            let mut st = self.lock_state();
            {
                let existing = st.prototypes.get(concept_id);
                if let Some(existing) = existing {
                    for p in existing {
                        if ncc(&p.data, &pt.data) > 0.97 {
                            return Ok(false);
                        }
                    }
                }
            }
            let mut list = st.prototypes.get(concept_id).cloned().unwrap_or_default();
            if list.len() >= MAX_PROTOTYPES {
                // Drop the weakest (most misses).
                let mut weakest = 0usize;
                for (i, p) in list.iter().enumerate() {
                    if p.misses - p.hits > list[weakest].misses - list[weakest].hits {
                        weakest = i;
                    }
                }
                list.remove(weakest);
            }
            list.push(pt);
            st.prototypes.insert(concept_id.to_string(), list.clone());
            (list, st.env.clone())
        };
        let store = match self.store() {
            Some(s) if !env.is_empty() => s,
            _ => return Ok(true),
        };
        for p in &list {
            store.save_prototype(&env, p)?;
        }
        Ok(true)
    }

    /// Returns a snapshot of the learned prototypes (concept id → patterns).
    pub fn prototypes_snapshot(&self) -> HashMap<String, Vec<Prototype>> {
        self.lock_state().prototypes.clone()
    }
}

/// prototypeProber matches learned pixel prototypes of concepts against
/// candidate items.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrototypeProber;

impl Prober for PrototypeProber {
    fn id(&self) -> &str {
        "pixel.prototype"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Matches learned pixel patterns (prototypes captured from confirmed instances) against each candidate item by normalized correlation."
    }

    // Needs: pixel patterns are matched on anything that can stand for a
    // concept: panel items (launchers), window buttons, icons and windows.
    fn needs(&self) -> Vec<String> {
        vec![
            "desktop.panel-button".into(),
            "desktop.window-button".into(),
            "desktop.icon".into(),
            "desktop.window".into(),
        ]
    }

    fn probe(&self, ctx: &Ctx, obs: &Observation, px: &Pixels, scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
        let _ = ctx;
        let s = match &scope.space {
            Some(s) => s.clone(),
            None => return Ok(Vec::new()),
        };
        let mut rect = scope.rect;
        if let Some(anchor) = &scope.anchor {
            if let Some(cr) = rect_from_details(&anchor.details) {
                if cr.area() > 0 {
                    rect = cr;
                }
            }
        }
        // The extent a prober finds may differ a little from the extent an
        // example was taught with (a window's body without its header), so a
        // few nearby extents are tried and the best match wins.
        // Both extents an anchor offers are tried: the extent its prober found
        // and the content extent inside it (an item vs the icon inside it).
        let mut variants = vec![rect];
        if scope.rect.area() > 0 && scope.rect != rect {
            variants.push(scope.rect);
        }
        if let Some(anchor) = &scope.anchor {
            if anchor.concept_id == "desktop.window" {
                variants.push(Rect::new(rect.x0, (rect.y0 - 30).max(0), rect.x1, rect.y1));
                variants.push(Rect::new(rect.x0, rect.y0, rect.x1, obs.h.min(rect.y1 + 4)));
            }
        }
        let prototypes = s.prototypes_snapshot();
        if prototypes.is_empty() {
            return Ok(Vec::new()); // nothing learned yet: identity comes from structure
        }
        struct Match {
            concept_id: String,
            pt: Prototype,
            ncc: f64,
        }
        let mut best_of: HashMap<String, Match> = HashMap::new();
        for v in &variants {
            let sample = normalize(&px.sample_grid(*v, PROTO_W, PROTO_H));
            for (concept_id, list) in &prototypes {
                for pt in list {
                    let val = ncc(&pt.data, &sample);
                    if val <= PROTO_NCC_FLOOR {
                        continue;
                    }
                    let better = match best_of.get(concept_id) {
                        Some(b) => val > b.ncc,
                        None => true,
                    };
                    if better {
                        best_of.insert(concept_id.clone(), Match { concept_id: concept_id.clone(), pt: pt.clone(), ncc: val });
                    }
                }
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        for best in best_of.values() {
            let conf = round_to(clamp((best.ncc - PROTO_NCC_FLOOR) / PROTO_NCC_SPAN, 0.0, 0.98), 2);
            let mut details: HashMap<String, serde_json::Value> = HashMap::new();
            details.insert("ncc".to_string(), serde_json::json!(round_to(best.ncc, 3)));
            details.insert("patternRect".to_string(), rect_details(rect));
            details.insert("shape".to_string(), serde_json::json!("rectangle"));
            details.insert("shapeConf".to_string(), serde_json::json!(0.7));
            details.insert("capturedAt".to_string(), serde_json::json!(best.pt.created_at));
            let _ = &best.concept_id;
            out.push(Evidence {
                concept_id: best.concept_id.clone(),
                prober_id: "pixel.prototype".into(),
                conf,
                rect: scope.rect,
                at: Utc::now(),
                details,
                ..Default::default()
            });
        }
        let _ = Duration::ZERO;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_centers_and_scales() {
        let v = vec![1.0f32, 2.0, 3.0, 4.0];
        let n = normalize(&v);
        let mean: f64 = n.iter().map(|x| *x as f64).sum::<f64>() / n.len() as f64;
        assert!(mean.abs() < 1e-5, "mean = {}", mean);
        let var: f64 = n.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / n.len() as f64;
        assert!((var - 1.0).abs() < 1e-4, "variance = {}", var);
    }

    #[test]
    fn ncc_of_identical_vectors_is_one() {
        let a = normalize(&[0.1f32, 0.9, 0.3, 0.7, 0.2]);
        assert!((ncc(&a, &a) - 1.0).abs() < 1e-6);
        assert_eq!(ncc(&a, &[1.0f32]), 0.0, "length mismatch has no correlation");
    }
}
