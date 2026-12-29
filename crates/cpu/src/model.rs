use anyhow::{Result, ensure};
use safetensors::SafeTensors;
use serde::Deserialize;

use crate::quant::{GROUP, Matrix, floats};

#[derive(Deserialize)]
struct Quantization {
    bits: usize,
    group_size: usize,
    embed_bits: Option<usize>,
    embed_group_size: Option<usize>,
}

#[derive(Deserialize)]
struct Config {
    model_type: String,
    vocab_size: usize,
    hidden_size: usize,
    intermediate_size: usize,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    num_key_value_heads: usize,
    head_dim: usize,
    rms_norm_eps: f32,
    rope_theta: f32,
    tie_word_embeddings: bool,
    snlm_log_z: f32,
    quantization: Quantization,
}

// This first backend supports the released keyboard architecture only.
// Q spans 2048 features even though the residual stream has width 1024.
pub(crate) const HIDDEN: usize = 1024;
pub(crate) const DIM: usize = 128;
pub(crate) const HEADS: usize = 16;
pub(crate) const KV_HEADS: usize = 8;
const INTERMEDIATE: usize = 3072;
const LAYERS: usize = 12;

impl Config {
    fn validate(&self) -> Result<()> {
        let q = &self.quantization;
        ensure!(
            self.model_type == "qwen3"
                && self.tie_word_embeddings
                && self.num_hidden_layers == LAYERS
                && self.hidden_size == HIDDEN
                && self.intermediate_size == INTERMEDIATE
                && self.num_attention_heads == HEADS
                && self.num_key_value_heads == KV_HEADS
                && self.head_dim == DIM
                && self.vocab_size == 36864,
            "expected Chime's tied 12-layer keyboard model"
        );
        ensure!(
            matches!(q.bits, 4 | 8)
                && q.embed_bits.unwrap_or(q.bits) == 8
                && q.group_size == GROUP
                && q.embed_group_size.unwrap_or(GROUP) == GROUP,
            "expected Q4/Q8 groups of 64"
        );
        ensure!(
            self.rms_norm_eps.is_finite()
                && self.rms_norm_eps > 0.
                && self.rope_theta.is_finite()
                && self.rope_theta > 1.
                && self.snlm_log_z.is_finite(),
            "invalid normalization or RoPE parameters"
        );
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) enum Projection<'a> {
    Q4(Matrix<'a, 4>),
    Q8(Matrix<'a, 8>),
}

impl Projection<'_> {
    pub fn batch(&self, inputs: &[Vec<f32>]) -> Vec<Vec<f32>> {
        match self {
            Self::Q4(m) => m.batch(inputs),
            Self::Q8(m) => m.batch(inputs),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Layer<'a> {
    pub q: Projection<'a>,
    pub k: Projection<'a>,
    pub v: Projection<'a>,
    pub o: Projection<'a>,
    pub gate: Projection<'a>,
    pub up: Projection<'a>,
    pub down: Projection<'a>,
    pub input_norm: Vec<f32>,
    pub post_norm: Vec<f32>,
    pub q_norm: Vec<f32>,
    pub k_norm: Vec<f32>,
}

impl<'a> Layer<'a> {
    fn load(t: &SafeTensors<'a>, i: usize, bits: usize) -> Result<Self> {
        let matrix = |name: &str, rows, width| {
            let path = format!("model.layers.{i}.{name}");
            if bits == 4 {
                Matrix::load(t, &path, rows, width).map(Projection::Q4)
            } else {
                Matrix::load(t, &path, rows, width).map(Projection::Q8)
            }
        };
        let norm =
            |name: &str, width| floats(t, &format!("model.layers.{i}.{name}.weight"), &[width]);
        Ok(Self {
            q: matrix("self_attn.q_proj", HEADS * DIM, HIDDEN)?,
            k: matrix("self_attn.k_proj", KV_HEADS * DIM, HIDDEN)?,
            v: matrix("self_attn.v_proj", KV_HEADS * DIM, HIDDEN)?,
            o: matrix("self_attn.o_proj", HIDDEN, HEADS * DIM)?,
            gate: matrix("mlp.gate_proj", INTERMEDIATE, HIDDEN)?,
            up: matrix("mlp.up_proj", INTERMEDIATE, HIDDEN)?,
            down: matrix("mlp.down_proj", HIDDEN, INTERMEDIATE)?,
            input_norm: norm("input_layernorm", HIDDEN)?,
            post_norm: norm("post_attention_layernorm", HIDDEN)?,
            q_norm: norm("self_attn.q_norm", DIM)?,
            k_norm: norm("self_attn.k_norm", DIM)?,
        })
    }
}

/// Immutable keyboard weights. Packed matrices borrow the caller's model bytes.
pub struct Model<'a> {
    pub(crate) layers: Vec<Layer<'a>>,
    pub(crate) embed: Matrix<'a, 8>,
    pub(crate) norm: Vec<f32>,
    pub(crate) epsilon: f32,
    pub(crate) frequencies: Vec<f32>,
    pub(crate) log_z: f32,
}

impl std::fmt::Debug for Model<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("layers", &self.layers.len())
            .field("vocab", &self.embed.rows)
            .finish_non_exhaustive()
    }
}

impl<'a> Model<'a> {
    /// Parse config.json and the original model.safetensors without expanding dense weights.
    ///
    /// # Errors
    /// Rejects unsupported configurations, missing tensors and invalid layouts.
    pub fn load(config: &[u8], bytes: &'a [u8]) -> Result<Self> {
        let c: Config = serde_json::from_slice(config)?;
        c.validate()?;
        let t = SafeTensors::deserialize(bytes)?;
        // Seven affine matrices and four RMS norms per layer, tied embedding and final norm.
        ensure!(
            t.len() == LAYERS * (7 * 3 + 4) + 4,
            "unexpected tensor count (biases or untied head?)"
        );
        let frequencies = (0..64u8)
            .map(|i| c.rope_theta.powf(-f32::from(i) / 64.))
            .collect();
        Ok(Self {
            layers: (0..LAYERS)
                .map(|i| Layer::load(&t, i, c.quantization.bits))
                .collect::<Result<_>>()?,
            embed: Matrix::load(&t, "model.embed_tokens", c.vocab_size, HIDDEN)?,
            norm: floats(&t, "model.norm.weight", &[HIDDEN])?,
            epsilon: c.rms_norm_eps,
            frequencies,
            log_z: c.snlm_log_z,
        })
    }

    /// Decode a single vocabulary row.
    ///
    /// # Errors
    /// Returns an error for an unknown token ID.
    pub fn embedding(&self, id: u32) -> Result<Vec<f32>> {
        ensure!((id as usize) < self.embed.rows, "unknown token {id}");
        Ok(self.embed.row(id as usize))
    }
}
