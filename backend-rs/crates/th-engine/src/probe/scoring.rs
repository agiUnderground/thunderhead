//! Port of `backend/internal/execution-engine/concept-space/v1/scoring.go`.
//!
//! Labeled samples and benchmark scoring: the probers are scored against
//! labeled boxes (greedy matching by IoU) and the scores are persisted and
//! rendered as a table.

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use th_core::{Ctx, Frame};

use crate::*;

/// A screenshot with the expected boxes of concepts.
#[derive(Clone, Debug)]
pub struct LabeledSample {
    pub name: String,
    pub image: Frame,
    pub labels: HashMap<String, Vec<Rect>>,
}

/// A collection of labeled samples.
#[derive(Clone, Debug, Default)]
pub struct SampleSet {
    pub samples: Vec<LabeledSample>,
}

#[derive(Deserialize)]
struct LabelsSpec {
    #[serde(default)]
    samples: Vec<LabelSpec>,
}

#[derive(Deserialize)]
struct LabelSpec {
    image: String,
    #[serde(default)]
    labels: HashMap<String, Vec<Rect>>,
}

/// Reads a sample directory: PNG files plus a labels.json of the form
/// `{"samples":[{"image":"a.png","labels":{"desktop.panel":[{"x0":0,"y0":0,"x1":1920,"y1":27}]}}]}`.
pub fn load_samples(dir: &str) -> anyhow::Result<SampleSet> {
    let path = std::path::Path::new(dir).join("labels.json");
    let raw = std::fs::read(&path).map_err(|e| anyhow::anyhow!("read labels.json: {e}"))?;
    let spec: LabelsSpec =
        serde_json::from_slice(&raw).map_err(|e| anyhow::anyhow!("parse labels.json: {e}"))?;
    let mut set = SampleSet::default();
    for mut s in spec.samples {
        let img_path = std::path::Path::new(dir).join(&s.image);
        let img = image::open(&img_path)
            .map_err(|e| anyhow::anyhow!("decode {}: {e}", s.image))?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let frame = Frame::from_rgba(w, h, rgba.into_raw());
        if s.labels.is_empty() {
            for (concept, boxes) in labels_from_filename(&s.image) {
                s.labels.insert(concept, boxes);
            }
        }
        let name = std::path::Path::new(&s.image)
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| s.image.clone());
        set.samples.push(LabeledSample { name, image: frame, labels: s.labels });
    }
    Ok(set)
}

/// Reserved for convention-based labels; samples use labels.json.
fn labels_from_filename(_name: &str) -> HashMap<String, Vec<Rect>> {
    HashMap::new()
}

/// Accumulates one (prober, concept) score while benchmarking.
fn acc_for<'a>(
    acc: &'a mut BTreeMap<String, ProberScore>,
    prober: &str,
    concept: &str,
) -> &'a mut ProberScore {
    let key = format!("{prober}|{concept}");
    acc.entry(key).or_insert_with(|| ProberScore {
        prober_id: prober.to_string(),
        concept_id: concept.to_string(),
        source: "benchmark".to_string(),
        updated_at: chrono::Utc::now(),
        ..ProberScore::default()
    })
}

impl Space {
    /// Runs every prober that can produce evidence for the labeled concepts
    /// and scores its predictions against the labels (IoU >= 0.3 counts as a
    /// hit). Scores are persisted with source "benchmark".
    pub fn benchmark_probers(
        &self,
        ctx: &Ctx,
        set: &SampleSet,
    ) -> anyhow::Result<Vec<ProberScore>> {
        let mut acc: BTreeMap<String, ProberScore> = BTreeMap::new();
        let mut runs: HashMap<String, i64> = HashMap::new();
        for sample in &set.samples {
            let obs = Observation::new_shared(0, Some(Arc::new(sample.image.clone())), None);
            // Deterministic order over the sample's labeled concepts.
            let mut concepts: Vec<&String> = sample.labels.keys().collect();
            concepts.sort();
            for concept_id in concepts {
                if self.ensure_evidence(ctx, &obs, concept_id, 0).is_err() {
                    if let Some(err) = ctx.err() {
                        return Err(anyhow::anyhow!("{err:?}"));
                    }
                }
                let preds = obs.evidence(concept_id);
                let labels: Vec<Rect> = sample.labels.get(concept_id).cloned().unwrap_or_default();
                // Greedy matching: best IoU first.
                let mut pairs: Vec<(usize, usize, f64, String)> = Vec::new();
                for (i, p) in preds.iter().enumerate() {
                    for (j, l) in labels.iter().enumerate() {
                        let iou = p.rect.iou(l);
                        if iou >= 0.3 {
                            pairs.push((i, j, iou, p.prober_id.clone()));
                        }
                    }
                }
                pairs.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
                let mut matched_pred: HashSet<usize> = HashSet::new();
                let mut matched_label: HashSet<usize> = HashSet::new();
                for (i, j, _iou, prober) in &pairs {
                    if matched_pred.contains(i) || matched_label.contains(j) {
                        continue;
                    }
                    matched_pred.insert(*i);
                    matched_label.insert(*j);
                    acc_for(&mut acc, prober, concept_id).tp += 1;
                }
                for (i, p) in preds.iter().enumerate() {
                    if !matched_pred.contains(&i) {
                        acc_for(&mut acc, &p.prober_id, concept_id).fp += 1;
                    }
                }
                for j in 0..labels.len() {
                    if !matched_label.contains(&j) {
                        // A missed label counts against every prober of the concept.
                        for pid in prober_ids_for(self, concept_id) {
                            acc_for(&mut acc, &pid, concept_id).fn_count += 1;
                        }
                    }
                }
            }
            for run in obs.runs() {
                let key = format!("{}|{}", run.prober_id, run.concept_id);
                *runs.entry(key.clone()).or_insert(0) += run.latency_ms as i64;
                acc_for(&mut acc, &run.prober_id, &run.concept_id).runs += 1;
            }
        }
        let mut out: Vec<ProberScore> = Vec::new();
        for (key, mut sc) in acc {
            let (prober, concept) = match key.split_once('|') {
                Some((a, b)) => (a.to_string(), b.to_string()),
                None => (key.clone(), String::new()),
            };
            sc.samples = set.samples.len() as i32;
            let ms = *runs.get(&key).unwrap_or(&0);
            sc.total_latency = Duration::from_millis(ms.max(0) as u64);
            if let Some(store) = self.store() {
                store.save_score(&sc)?;
            }
            {
                let mut st = self.lock_state();
                st.scores.insert(score_key(&prober, &concept, "benchmark"), sc.clone());
            }
            out.push(sc);
        }
        out.sort_by(|a, b| {
            if a.prober_id != b.prober_id {
                a.prober_id.cmp(&b.prober_id)
            } else {
                a.concept_id.cmp(&b.concept_id)
            }
        });
        Ok(out)
    }
}

/// Lists the probers of a concept and of the concepts that scope them.
fn prober_ids_for(s: &Space, concept_id: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    walk_probers(s, concept_id, 0, &mut seen, &mut out);
    out
}

fn walk_probers(
    s: &Space,
    id: &str,
    depth: i32,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if depth > 6 {
        return;
    }
    let Some(c) = s.graph().get(id) else {
        return;
    };
    for pid in &c.probers {
        if seen.insert(pid.clone()) {
            out.push(pid.clone());
        }
        if let Some(p) = s.registry().get(pid) {
            let needs = p.needs();
            if !needs.is_empty() {
                walk_probers(s, &needs[0], depth + 1, seen, out);
            }
        }
    }
    for aid in s.graph().anchor_concepts(id) {
        if aid != id {
            walk_probers(s, &aid, depth + 1, seen, out);
        }
    }
}

/// Renders benchmark scores as an aligned text table.
pub fn format_score_table(scores: &[ProberScore]) -> String {
    let mut b = String::new();
    b.push_str(
        "PROBER            CONCEPT                       TP    FP    FN  PREC   REC     F1   AVG(ms)  SAMPLES\n",
    );
    for sc in scores {
        b.push_str(&format!(
            "{:<17} {:<28} {:>4} {:>5} {:>5}  {:.3}  {:.3}  {:.3}  {:>7.1}  {:>6}\n",
            sc.prober_id,
            sc.concept_id,
            sc.tp,
            sc.fp,
            sc.fn_count,
            sc.precision(),
            sc.recall(),
            sc.f1(),
            sc.avg_latency().as_micros() as f64 / 1000.0,
            sc.samples
        ));
    }
    b
}

// Keep the `Arc` import meaningful for the crate's shared registry types.
#[allow(dead_code)]
fn _arc_marker(_: Arc<()>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_table_lists_scores_aligned() {
        let sc = ProberScore {
            prober_id: "pixel.panel".into(),
            concept_id: "desktop.panel".into(),
            source: "benchmark".into(),
            tp: 9,
            fp: 1,
            fn_count: 0,
            runs: 2,
            total_latency: Duration::from_millis(40),
            samples: 1,
            ..ProberScore::default()
        };
        let table = format_score_table(&[sc]);
        assert_eq!(
            table,
            concat!(
                "PROBER            CONCEPT                       TP    FP    FN  PREC   REC     F1   AVG(ms)  SAMPLES\n",
                "pixel.panel       desktop.panel                   9     1     0  0.900  1.000  0.947     20.0       1\n"
            )
        );
        // An empty list is still the table header.
        assert_eq!(
            format_score_table(&[]),
            "PROBER            CONCEPT                       TP    FP    FN  PREC   REC     F1   AVG(ms)  SAMPLES\n"
        );
    }

    #[test]
    fn load_samples_reports_a_missing_labels_file() {
        let dir = std::env::temp_dir().join(format!("th-samples-missing-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let err = load_samples(dir.to_str().unwrap()).expect_err("no labels.json");
        assert!(format!("{err}").contains("read labels.json"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_samples_reads_images_and_boxes() {
        let dir = std::env::temp_dir().join(format!("th-samples-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 255, 255, 255]));
        img.save(dir.join("a.png")).expect("write png");
        std::fs::write(
            dir.join("labels.json"),
            r#"{"samples":[{"image":"a.png","labels":{"desktop.panel":[{"x0":0,"y0":0,"x1":4,"y1":2}]}}]}"#,
        )
        .expect("write labels");
        let set = load_samples(dir.to_str().unwrap()).expect("samples");
        assert_eq!(set.samples.len(), 1);
        assert_eq!(set.samples[0].name, "a");
        assert_eq!((set.samples[0].image.w, set.samples[0].image.h), (4, 2));
        assert_eq!(
            set.samples[0].labels["desktop.panel"],
            vec![Rect::new(0, 0, 4, 2)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_samples_reports_unparseable_labels() {
        let dir = std::env::temp_dir().join(format!("th-samples-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("labels.json"), "{not json").expect("write");
        let err = load_samples(dir.to_str().unwrap()).expect_err("bad json");
        assert!(format!("{err}").contains("parse labels.json"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
