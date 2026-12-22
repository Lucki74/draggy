//! LANCET's classifier head, ported from `bundle/classify.py` (MIT, Tanner Middleton): mean and max pooling over the
//! encoder's tokens, a 1536 to 256 projection, LayerNorm, then the [risk, ask] head, all in f64. Only the risk logit
//! sets the band; the ask logit is a diagnostic.

use serde::Deserialize;

use crate::Band;

#[derive(Debug, thiserror::Error)]
pub enum HeadError {
    #[error("the head description is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the head file is malformed: {0}")]
    Malformed(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadJson {
    format: String,
    dtype: String,
    byte_order: String,
    hidden: usize,
    proj_dim: usize,
    norm_eps: f64,
    tensors: Vec<TensorJson>,
}

#[derive(Deserialize)]
struct TensorJson {
    name: String,
    shape: Vec<usize>,
    offset: usize,
    bytes: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelJson {
    format: String,
    review_logit_threshold: f64,
    risky_logit_threshold: f64,
    calibration: Calibration,
}

#[derive(Deserialize)]
struct Calibration {
    bias: f64,
    scale: f64,
}

/// The band thresholds from `model.json`, on the calibrated risk logit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub review: f64,
    pub risky: f64,
    pub scale: f64,
    pub bias: f64,
}

impl Thresholds {
    pub fn from_model_json(text: &str) -> Result<Self, HeadError> {
        let model: ModelJson = serde_json::from_str(text)?;
        if model.format != crate::pins::MODEL_FORMAT {
            return Err(HeadError::Malformed(format!(
                "unsupported format {}",
                model.format
            )));
        }
        Ok(Self {
            review: model.review_logit_threshold,
            risky: model.risky_logit_threshold,
            scale: model.calibration.scale,
            bias: model.calibration.bias,
        })
    }

    pub fn band(&self, risk_logit: f64) -> Band {
        let z = self.scale * risk_logit + self.bias;
        if z >= self.risky {
            Band::Risky
        } else if z >= self.review {
            Band::Review
        } else {
            Band::NotFlagged
        }
    }
}

/// The head weights, widened to f64 once at load.
#[derive(Debug)]
pub struct Head {
    pub hidden: usize,
    proj_dim: usize,
    norm_eps: f64,
    projection: Vec<f64>,
    norm_weight: Vec<f64>,
    norm_bias: Vec<f64>,
    head_weight: Vec<f64>,
    head_bias: Vec<f64>,
}

impl Head {
    /// Reads `head.json` and the raw little-endian f32 tensors in `head.bin`.
    pub fn load(json: &str, bin: &[u8]) -> Result<Self, HeadError> {
        let meta: HeadJson = serde_json::from_str(json)?;
        if meta.format != "lancet-web-head-2"
            || meta.dtype != "float32"
            || meta.byte_order != "little"
        {
            return Err(HeadError::Malformed(format!(
                "unsupported head {}",
                meta.format
            )));
        }
        let tensor = |name: &str, shape: &[usize]| -> Result<Vec<f64>, HeadError> {
            let t = meta
                .tensors
                .iter()
                .find(|t| t.name == name)
                .ok_or_else(|| HeadError::Malformed(format!("no {name}")))?;
            let count: usize = shape.iter().product();
            if t.shape != shape || t.bytes != count * 4 {
                return Err(HeadError::Malformed(format!(
                    "{name} has shape {:?}",
                    t.shape
                )));
            }
            let raw = bin
                .get(t.offset..t.offset + t.bytes)
                .ok_or_else(|| HeadError::Malformed(format!("{name} is past the end")))?;
            Ok(raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f64::from(f32::from_le_bytes(*b)))
                .collect())
        };
        let (h, p) = (meta.hidden, meta.proj_dim);
        Ok(Self {
            hidden: h,
            proj_dim: p,
            norm_eps: meta.norm_eps,
            projection: tensor("projection", &[p, 2 * h])?,
            norm_weight: tensor("norm_weight", &[p])?,
            norm_bias: tensor("norm_bias", &[p])?,
            head_weight: tensor("head_weight", &[2, p])?,
            head_bias: tensor("head_bias", &[2])?,
        })
    }

    /// The [risk, ask] logits for the encoder's last hidden state, `tokens` rows of `hidden` values.
    pub fn logits(&self, hidden_state: &[f32], tokens: usize) -> Result<[f64; 2], HeadError> {
        let h = self.hidden;
        if tokens == 0 || hidden_state.len() != tokens * h {
            return Err(HeadError::Malformed(
                "the encoder output has the wrong size".into(),
            ));
        }
        let mut pooled = vec![0.0f64; 2 * h];
        for j in 0..h {
            let (mut sum, mut max) = (0.0f64, f64::NEG_INFINITY);
            for t in 0..tokens {
                let v = f64::from(hidden_state[t * h + j]);
                sum += v;
                max = max.max(v);
            }
            pooled[j] = sum / tokens as f64;
            pooled[h + j] = max;
        }
        let z: Vec<f64> = self
            .projection
            .chunks_exact(2 * h)
            .map(|row| row.iter().zip(&pooled).map(|(a, b)| a * b).sum())
            .collect();
        let n = self.proj_dim as f64;
        let mean = z.iter().sum::<f64>() / n;
        let var = z.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
        let denom = (var + self.norm_eps).sqrt();
        let normed: Vec<f64> = z
            .iter()
            .enumerate()
            .map(|(i, v)| (v - mean) / denom * self.norm_weight[i] + self.norm_bias[i])
            .collect();
        let mut out = [0.0f64; 2];
        for (k, slot) in out.iter_mut().enumerate() {
            let row = &self.head_weight[k * self.proj_dim..(k + 1) * self.proj_dim];
            *slot = row.iter().zip(&normed).map(|(a, b)| a * b).sum::<f64>() + self.head_bias[k];
        }
        if out.iter().all(|v| v.is_finite()) {
            Ok(out)
        } else {
            Err(HeadError::Malformed("nonfinite-model-output".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A head with hidden 2 and projection 2, small enough to check by hand.
    fn tiny() -> (String, Vec<u8>) {
        let tensors: [(&str, Vec<usize>, Vec<f32>); 5] = [
            // z0 = mean0 + max1, z1 = 0
            (
                "projection",
                vec![2, 4],
                vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            ),
            ("norm_weight", vec![2], vec![1.0, 1.0]),
            ("norm_bias", vec![2], vec![0.0, 0.0]),
            ("head_weight", vec![2, 2], vec![1.0, 0.0, 0.0, 1.0]),
            ("head_bias", vec![2], vec![0.5, 0.0]),
        ];
        let mut bin = Vec::new();
        let mut meta = Vec::new();
        for (name, shape, values) in tensors {
            meta.push(serde_json::json!({"name": name, "shape": shape, "offset": bin.len(), "bytes": values.len() * 4}));
            for v in values {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let json = serde_json::json!({
            "format": "lancet-web-head-2", "dtype": "float32", "byteOrder": "little", "order": "C",
            "hidden": 2, "projDim": 2, "normEps": 0.0, "tensors": meta,
        });
        (json.to_string(), bin)
    }

    #[test]
    fn pools_projects_normalises_and_scores() {
        let (json, bin) = tiny();
        let head = Head::load(&json, &bin).unwrap();
        // Tokens (1, 2) and (3, 0): mean0 = 2, max1 = 2, so z = [4, 0]; LayerNorm gives [1, -1].
        let [risk, ask] = head.logits(&[1.0, 2.0, 3.0, 0.0], 2).unwrap();
        assert!((risk - 1.5).abs() < 1e-9, "{risk}");
        assert!((ask + 1.0).abs() < 1e-9, "{ask}");
    }

    #[test]
    fn a_wrong_sized_output_is_an_error() {
        let (json, bin) = tiny();
        let head = Head::load(&json, &bin).unwrap();
        assert!(head.logits(&[1.0, 2.0, 3.0], 2).is_err());
        assert!(head.logits(&[], 0).is_err());
    }

    #[test]
    fn a_truncated_head_file_is_refused() {
        let (json, bin) = tiny();
        assert!(Head::load(&json, &bin[..bin.len() - 4]).is_err());
    }

    #[test]
    fn bands_follow_the_logit_thresholds() {
        let model = serde_json::json!({
            "format": crate::pins::MODEL_FORMAT,
            "reviewLogitThreshold": 3.714, "riskyLogitThreshold": 4.507,
            "calibration": {"bias": 0.0, "scale": 1.0},
        });
        let t = Thresholds::from_model_json(&model.to_string()).unwrap();
        assert_eq!(t.band(0.0), Band::NotFlagged);
        assert_eq!(t.band(3.8), Band::Review);
        assert_eq!(t.band(4.6), Band::Risky);
    }
}
