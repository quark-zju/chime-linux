//! Causal prefix evaluation and layer-wise batched beam expansion.
use std::sync::Arc;

use anyhow::{Result, ensure};

use crate::model::{DIM, HEADS, KV_HEADS, Layer, Model};

fn rms(x: &mut [f32], weights: &[f32], epsilon: f32) {
    debug_assert_eq!(x.len(), weights.len());
    let square_sum: f32 = x.iter().map(|v| v * v).sum();
    #[allow(clippy::cast_precision_loss)] // Only 128 or 1024 features.
    let size = x.len() as f32;
    let scale = (square_sum / size + epsilon).sqrt().recip();
    for (v, w) in x.iter_mut().zip(weights) {
        *v = (*v * scale) * w;
    }
}

fn rotate(x: &mut [f32], norm: &[f32], epsilon: f32, angles: &[(f32, f32)]) {
    for head in x.as_chunks_mut::<DIM>().0 {
        rms(head, norm, epsilon);
        let (left, right) = head.split_at_mut(DIM / 2);
        for ((a, b), &(sin, cos)) in left.iter_mut().zip(right).zip(angles) {
            (*a, *b) = (*a * cos - *b * sin, *b * cos + *a * sin);
        }
    }
}

fn softmax(scores: &mut [f32]) {
    let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for s in scores.iter_mut() {
        *s = (*s - max).exp();
    }
    let sum: f32 = scores.iter().sum();
    for s in scores {
        *s /= sum;
    }
}

struct Kv {
    key: Vec<f32>,
    value: Vec<f32>,
}
type Token = Vec<Kv>;

fn attend(q: &[f32], past: &[Arc<Token>], layer: usize, current: &Kv) -> Vec<f32> {
    let mut output = vec![0.; HEADS * DIM];
    let mut scores = Vec::with_capacity(past.len() + 1);
    let history = past
        .iter()
        .map(|t| &t[layer])
        .chain(std::iter::once(current));
    for (h, (query, out)) in q
        .as_chunks::<DIM>()
        .0
        .iter()
        .zip(output.as_chunks_mut::<DIM>().0)
        .enumerate()
    {
        let start = (h / (HEADS / KV_HEADS)) * DIM;
        let range = start..start + DIM;
        scores.clear();
        for kv in history.clone() {
            let dot: f32 = query
                .iter()
                .zip(&kv.key[range.clone()])
                .map(|(a, b)| a * b)
                .sum();
            scores.push(dot / 128_f32.sqrt());
        }
        softmax(&mut scores);
        for (kv, &p) in history.clone().zip(&scores) {
            for (y, v) in out.iter_mut().zip(&kv.value[range.clone()]) {
                *y += p * v;
            }
        }
    }
    output
}

impl Layer<'_> {
    fn step(
        &self,
        x: &mut [Vec<f32>],
        states: &[State<'_, '_>],
        index: usize,
        epsilon: f32,
        angles: &[Vec<(f32, f32)>],
    ) -> Vec<Kv> {
        let mut input = x.to_vec();
        for row in &mut input {
            rms(row, &self.input_norm, epsilon);
        }
        let mut q = self.q.batch(&input);
        let mut kv = Vec::with_capacity(x.len());
        let mut attended = Vec::with_capacity(x.len());
        for (i, (mut key, value)) in self
            .k
            .batch(&input)
            .into_iter()
            .zip(self.v.batch(&input))
            .enumerate()
        {
            rotate(&mut q[i], &self.q_norm, epsilon, &angles[i]);
            rotate(&mut key, &self.k_norm, epsilon, &angles[i]);
            let current = Kv { key, value };
            attended.push(attend(&q[i], &states[i].tokens, index, &current));
            kv.push(current);
        }
        add_residual(x, self.o.batch(&attended));
        for (row, hidden) in input.iter_mut().zip(x.iter()) {
            row.copy_from_slice(hidden);
            rms(row, &self.post_norm, epsilon);
        }
        let mut gate = self.gate.batch(&input);
        for (row, up) in gate.iter_mut().zip(self.up.batch(&input)) {
            for (g, u) in row.iter_mut().zip(up) {
                *g = (*g / (1. + (-*g).exp())) * u;
            }
        }
        add_residual(x, self.down.batch(&gate));
        kv
    }
}

fn add_residual(x: &mut [Vec<f32>], delta: Vec<Vec<f32>>) {
    for (row, d) in x.iter_mut().zip(delta) {
        for (v, y) in row.iter_mut().zip(d) {
            *v += y;
        }
    }
}

/// A causal token history. Clones share immutable KV blocks and can be advanced independently.
#[derive(Clone)]
pub struct State<'m, 'a> {
    model: &'m Model<'a>,
    tokens: Vec<Arc<Token>>,
    pub(crate) ids: Vec<u32>,
    hidden: Vec<f32>,
}

impl std::fmt::Debug for State<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("tokens", &self.tokens.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Model<'a> {
    /// Run a nonempty prefix through every layer.
    ///
    /// # Errors
    /// Rejects empty input or an invalid token.
    pub fn forward(&self, ids: &[u32]) -> Result<State<'_, 'a>> {
        ensure!(!ids.is_empty(), "empty prefix");
        let mut state = State {
            model: self,
            tokens: Vec::new(),
            ids: Vec::new(),
            hidden: Vec::new(),
        };
        for &id in ids {
            state.push(id)?;
        }
        Ok(state)
    }
}

// A cache entry owns only the final token, never its ancestors.
#[derive(Clone)]
pub(crate) struct Suffix {
    kv: Arc<Token>,
    hidden: Vec<f32>,
}

impl State<'_, '_> {
    pub(crate) fn belongs_to(&self, model: &Model<'_>) -> bool {
        std::ptr::eq(self.model, model)
    }

    pub(crate) fn suffix(&self) -> Option<Suffix> {
        Some(Suffix {
            kv: self.tokens.last()?.clone(),
            hidden: self.hidden.clone(),
        })
    }

    pub(crate) fn restore(&self, id: u32, suffix: Suffix) -> Self {
        let mut child = self.clone();
        child.tokens.push(suffix.kv);
        child.ids.push(id);
        child.hidden = suffix.hidden;
        child
    }

    /// Append a token without changing any sibling branch.
    ///
    /// # Errors
    /// Invalid tokens and positions leave the current state untouched.
    pub fn push(&mut self, id: u32) -> Result<()> {
        Self::advance(std::slice::from_mut(self), &[id], || true)
    }

    pub(crate) fn advance(
        states: &mut [Self],
        ids: &[u32],
        active: impl Fn() -> bool,
    ) -> Result<()> {
        ensure!(
            !states.is_empty() && states.len() == ids.len(),
            "invalid batch"
        );
        let model = states[0].model;
        let mut x = Vec::with_capacity(states.len());
        let mut angles = Vec::with_capacity(states.len());
        let mut tokens: Vec<Token> = Vec::with_capacity(states.len());
        for (state, &id) in states.iter().zip(ids) {
            ensure!(std::ptr::eq(state.model, model), "different models");
            x.push(model.embedding(id)?);
            let pos = f32::from(u16::try_from(state.tokens.len())?);
            angles.push(
                model
                    .frequencies
                    .iter()
                    .map(|f| (pos * f).sin_cos())
                    .collect(),
            );
            tokens.push(Vec::with_capacity(model.layers.len()));
        }
        for (i, layer) in model.layers.iter().enumerate() {
            ensure!(active(), "cancelled");
            for (token, kv) in
                tokens
                    .iter_mut()
                    .zip(layer.step(&mut x, states, i, model.epsilon, &angles))
            {
                token.push(kv);
            }
        }
        for (((state, token), mut hidden), &id) in states.iter_mut().zip(tokens).zip(x).zip(ids) {
            state.ids.push(id);
            rms(&mut hidden, &model.norm, model.epsilon);
            state.tokens.push(Arc::new(token));
            state.hidden = hidden;
        }
        Ok(())
    }

    /// Last token's hidden vector after the final RMS normalization.
    #[must_use]
    pub fn hidden(&self) -> &[f32] {
        &self.hidden
    }

    /// Last token's key and value for each layer, flattened by KV head.
    pub fn last_kv(&self) -> impl Iterator<Item = (&[f32], &[f32])> {
        self.tokens
            .last()
            .into_iter()
            .flat_map(|t| t.iter().map(|kv| (kv.key.as_slice(), kv.value.as_slice())))
    }

    /// Initial Route A scores, normalized over the entire vocabulary.
    #[must_use]
    pub fn prefix_scores(&self) -> Vec<f32> {
        let mut logits = self.model.embed.project(&self.hidden);
        let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let sum: f64 = logits.iter().map(|l| f64::from((*l - max).exp())).sum();
        #[allow(clippy::cast_possible_truncation)]
        let log_z = max + sum.ln() as f32;
        for v in &mut logits {
            *v -= log_z;
        }
        logits
    }

    /// Self-normalized candidate scores, preserving input order and duplicates.
    ///
    /// # Errors
    /// Returns an error if a candidate ID is outside the vocabulary.
    pub fn sparse_scores(&self, ids: &[u32]) -> Result<Vec<f32>> {
        ids.iter()
            .map(|&id| {
                ensure!(
                    (id as usize) < self.model.embed.rows,
                    "unknown candidate {id}"
                );
                Ok(self.model.embed.dot(id as usize, &self.hidden) - self.model.log_z)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_heads_share_values_across_the_causal_prefix() {
        let kv = |offset: f32| Kv {
            key: vec![0.; KV_HEADS * DIM],
            value: (0..8u8)
                .flat_map(|i| [offset + f32::from(i); DIM])
                .collect(),
        };
        let past = vec![Arc::new(vec![kv(0.)])];
        let out = attend(&[0.; HEADS * DIM], &past, 0, &kv(2.));
        for h in 0..16u8 {
            let start = usize::from(h) * DIM;
            assert_eq!(&out[start..start + DIM], &[1. + f32::from(h / 2); DIM]);
        }
    }

    #[test]
    fn rope_pairs_the_two_halves_after_normalization() {
        let mut head = [1.; DIM];
        rotate(&mut head, &[1.; DIM], 0., &[(1., 0.); DIM / 2]);
        assert_eq!(head[..DIM / 2], [-1.; DIM / 2]);
        assert_eq!(head[DIM / 2..], [1.; DIM / 2]);
    }
}
