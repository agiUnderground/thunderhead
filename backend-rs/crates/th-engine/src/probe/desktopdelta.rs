//! Port of `backend/internal/execution-engine/concept-space/v1/desktopdelta.go`.

use crate::*;

use std::sync::Arc;

/// Finds windows from what is no longer the desktop. The space remembers the
/// bare desktop cell by cell (`learn_background`); a cluster of cells that
/// differ from it, dense enough and box-shaped, is something covering the
/// desktop — most likely a window, whatever its colors and even when no
/// header or cover prober could place it. This is the "color delta over
/// time" cue, and it needs nothing of the window itself.
pub struct DesktopDeltaProber;

impl Prober for DesktopDeltaProber {
    fn id(&self) -> &str {
        "pixel.desktop-delta"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds windows from the remembered desktop: a dense box-shaped cluster of cells that no longer show the desktop is something covering it."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        _px: &mut Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        let Some((bg_val, bg_known, bg_w)) = s.background_grid() else {
            return Ok(Vec::new());
        };
        if bg_w == 0
            || bg_val.is_empty()
            || !s.any_background_known()
            || obs.w != bg_w * BG_STRIDE
        {
            return Ok(Vec::new());
        }
        let gw = bg_w;
        let gh = (obs.h + BG_STRIDE - 1) / BG_STRIDE;
        if (bg_val.len() as i32) < gw * gh {
            return Ok(Vec::new());
        }
        // Already placed by a prober that saw the window itself: nothing to add.
        let mut known: Vec<Rect> = obs
            .evidence_all(C_WINDOW)
            .iter()
            .map(|e| e.rect)
            .collect();
        let ncells = (gw * gh) as usize;
        let mut changed = vec![false; ncells];
        let mut known_cells = 0i32;
        // Every other cell (16 px) is enough to see a window-sized cluster.
        let mut cy = 0;
        while cy < gh {
            let mut cx = 0;
            while cx < gw {
                let i = (cy * gw + cx) as usize;
                if bg_known[i] {
                    known_cells += 1;
                    let x = (cx * BG_STRIDE + BG_STRIDE / 2).min(obs.w - 1);
                    let y = (cy * BG_STRIDE + BG_STRIDE / 2).min(obs.h - 1);
                    let c = obs.pix[(y * obs.w + x) as usize];
                    if dist(c, bg_val[i]) > BG_TOLERANCE + 16 {
                        changed[i] = true;
                    }
                }
                cx += 2;
            }
            cy += 2;
        }
        if known_cells < gw * gh / 4 {
            return Ok(Vec::new()); // the desktop is not remembered well enough yet
        }
        let mut out: Vec<Evidence> = Vec::new();
        let mut seen = vec![false; ncells];
        for start in 0..ncells {
            if !changed[start]
                || seen[start]
                || (start as i32 % gw) % 2 != 0
                || ((start as i32) / gw) % 2 != 0
            {
                continue;
            }
            if ctx.is_done() {
                return Ok(out);
            }
            // Flood the cluster on the cell grid.
            let mut queue = vec![start as i32];
            seen[start] = true;
            let (mut x0, mut y0, mut x1, mut y1) = (gw, gh, -1, -1);
            let mut n = 0i32;
            while let Some(i) = queue.pop() {
                n += 1;
                let (cx, cy) = (i % gw, i / gw);
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
                for d in [2, -2, 2 * gw, -2 * gw] {
                    let j = i + d;
                    if (d == 2 && cx >= gw - 2)
                        || (d == -2 && cx < 2)
                        || j < 0
                        || j >= ncells as i32
                        || seen[j as usize]
                        || !changed[j as usize]
                    {
                        continue;
                    }
                    seen[j as usize] = true;
                    queue.push(j);
                }
            }
            let box_ = Rect::new(
                x0 * BG_STRIDE,
                y0 * BG_STRIDE,
                obs.w.min((x1 + 1) * BG_STRIDE),
                obs.h.min((y1 + 1) * BG_STRIDE),
            );
            // big enough, and at least 40% dense
            if box_.w() < 160 || box_.h() < 100 || n * 10 < (x1 - x0 + 1) / 2 * ((y1 - y0 + 1) / 2) * 4 {
                continue;
            }
            if self.is_panel(obs, box_) {
                continue;
            }
            if known.iter().any(|k| k.iou(&box_) > 0.5) {
                continue;
            }
            known.push(box_);
            out.push(ev("geo.rectangle", self.id(), 0.7, box_, serde_json::Value::Null));
            out.push(ev(C_WINDOW, self.id(), 0.72, box_, json!({"from": "desktop-delta"})));
        }
        Ok(out)
    }
}

impl DesktopDeltaProber {
    /// Reports whether the box is a panel: a band at the screen's edge that
    /// the panel prober already placed.
    fn is_panel(&self, obs: &Arc<Observation>, box_: Rect) -> bool {
        for pn in obs.evidence("desktop.panel") {
            if pn.rect.iou(&box_) > 0.3
                || (pn.rect.w() >= obs.w / 2 && pn.rect.h() <= 60 && box_.h() <= 60)
            {
                return true;
            }
        }
        box_.h() <= 60
            && (box_.y0 <= 2 || box_.y1 >= obs.h - 2)
            && box_.w() >= obs.w / 3
    }
}
