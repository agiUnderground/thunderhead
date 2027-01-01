//! Port of `backend/internal/execution-engine/concept-space/v1/teach.go`.
//!
//! Teaching gives the engine knowledge about an environment from examples: a
//! labeled rectangle of a screenshot becomes the pixel prototype of a concept
//! ("this icon is the file manager", "this window is the terminal").
//! Prototypes are stored per environment and are how a concept that is not on
//! screen is found through what represents it. Nothing about a desktop is
//! written in code: the engine learns it from examples or from its own
//! confirmed experience.

use crate::*;
use std::path::Path;
use std::sync::Arc;
use th_core::Frame;

impl Space {
    /// Stores the pixel pattern of a rect of an image as a prototype of a
    /// concept (its "this is what it looks like" example).
    pub fn teach(&self, concept_id: &str, img: Option<Arc<Frame>>, r: Rect) -> anyhow::Result<()> {
        if self.graph().get(concept_id).is_none() {
            anyhow::bail!("unknown concept {:?}", concept_id);
        }
        let obs = Observation::new_shared(0, img, None);
        let r = r.clamp(obs.w, obs.h);
        if r.w() < 4 || r.h() < 4 {
            anyhow::bail!("rect {{{} {} {} {}}} is too small to teach", r.x0, r.y0, r.x1, r.y1);
        }
        let px = Pixels::new(obs.clone(), "pixel.prototype");
        self.capture_prototype(concept_id, &px, r).map(|_| ())
    }

    /// Teaches from an observation the engine already holds.
    pub fn teach_frame(&self, concept_id: &str, obs: &Arc<Observation>, r: Rect) -> anyhow::Result<()> {
        if self.graph().get(concept_id).is_none() {
            anyhow::bail!("unknown concept {:?}", concept_id);
        }
        let px = Pixels::new(obs.clone(), "pixel.prototype");
        self.capture_prototype(concept_id, &px, r.clamp(obs.w, obs.h)).map(|_| ())
    }

    /// Teaches every labeled rectangle of a sample directory (PNG files plus a
    /// labels.json, the same format the scoring harness uses) and returns how
    /// many patterns were learned.
    pub fn import_samples(&self, dir: &str) -> anyhow::Result<usize> {
        let set = load_samples(dir)?;
        let mut n = 0usize;
        for sample in &set.samples {
            for (concept_id, rects) in &sample.labels {
                if self.graph().get(concept_id).is_none() {
                    continue;
                }
                for r in rects {
                    let obs = Observation::new_shared(0, Some(Arc::new(sample.image.clone())), None);
                    let px = Pixels::new(obs.clone(), "pixel.prototype");
                    if let Ok(added) = self.capture_prototype(concept_id, &px, r.clamp(obs.w, obs.h)) {
                        if added {
                            n += 1;
                        }
                    }
                }
            }
        }
        Ok(n)
    }
}

/// Writes an image as PNG (for tools that capture teaching samples).
pub fn save_sample_png(path: &str, img: &Frame) -> anyhow::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let buf = image::RgbaImage::from_raw(img.w, img.h, img.data.clone())
        .ok_or_else(|| anyhow::anyhow!("frame data length mismatch"))?;
    buf.save(path)?;
    Ok(())
}
