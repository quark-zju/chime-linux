//! In-process Route A adapter for the base model (no `LoRA`).
use std::cell::RefCell;

use chime_neural::{
    BeamCancelToken,
    beam_decoder::{BeamKv, BeamLmBackend},
};
use hashlink::LinkedHashMap;

use crate::{Model, State, forward::Suffix};

#[derive(Default)]
struct Cache {
    entries: LinkedHashMap<Vec<u32>, Suffix>,
    hits: usize,
    misses: usize,
}

impl BeamKv for State<'_, '_> {
    fn estimated_suffix_bytes(&self) -> usize {
        self.last_kv()
            .map(|(k, v)| size_of_val(k) + size_of_val(v))
            .sum::<usize>()
            + size_of_val(self.hidden())
    }
}

struct Prefix<'a> {
    ids: Vec<u32>,
    state: State<'a, 'a>,
    scores: Vec<f32>,
}

/// Reuse one backend across searches with the same left context.
pub struct Backend<'a> {
    model: &'a Model<'a>,
    prefix: RefCell<Option<Prefix<'a>>>,
    cache: RefCell<Cache>,
    capacity: usize,
    cancel: Option<BeamCancelToken<'a>>,
}

impl<'a> Backend<'a> {
    /// Create an empty prefix cache with optional request cancellation.
    #[must_use]
    pub fn new(model: &'a Model<'a>, cancel: Option<BeamCancelToken<'a>>) -> Self {
        Self {
            model,
            prefix: RefCell::new(None),
            cache: RefCell::default(),
            capacity: 256,
            cancel,
        }
    }

    /// Limit retained suffixes (about 100 KiB each). Zero disables reuse.
    #[must_use]
    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self.cache = RefCell::default();
        self
    }

    /// Bind the next request without losing completed work from earlier keys.
    pub fn set_cancel(&mut self, cancel: Option<BeamCancelToken<'a>>) {
        self.cancel = cancel;
    }

    /// Return cumulative reused rows, requested new rows and resident entries.
    #[must_use]
    pub fn cache_stats(&self) -> (usize, usize, usize) {
        let c = self.cache.borrow();
        (c.hits, c.misses, c.entries.len())
    }

    /// Drop all context at a focus or privacy boundary.
    pub fn clear(&mut self) {
        self.prefix.take();
        self.cache.take();
    }

    fn active(&self) -> Option<()> {
        (!self.cancel.is_some_and(BeamCancelToken::is_cancelled)).then_some(())
    }

    fn step(
        &self,
        parents: &[&State<'a, 'a>],
        tokens: &[u32],
        allowed: &[u32],
        retain: bool,
    ) -> Option<(Vec<f32>, Vec<State<'a, 'a>>)> {
        // Bound scratch storage and check cancellation at each transformer layer.
        const BATCH: usize = 16;
        enum Row {
            Cached(Suffix),
            Pending(usize),
        }
        if parents.len() != tokens.len() {
            return None;
        }
        let mut scores = Vec::with_capacity(tokens.len().checked_mul(allowed.len())?);
        let mut children = Vec::new();
        for (group, ids) in parents.chunks(BATCH).zip(tokens.chunks(BATCH)) {
            self.active()?;
            let mut cache = self.cache.borrow_mut();
            let mut pending = Vec::new();
            let mut batch = Vec::new();
            let mut order = Vec::new();
            for (&parent, &id) in group.iter().zip(ids) {
                if !parent.belongs_to(self.model) {
                    return None;
                }
                let mut key = parent.ids.clone();
                key.push(id);
                if let Some(suffix) = cache.entries.to_back(&key).cloned() {
                    cache.hits += 1;
                    order.push(Row::Cached(suffix));
                } else if self.capacity > 0
                    && let Some(index) = batch
                        .iter()
                        .zip(&pending)
                        .position(|(p, t): (&State<'_, '_>, &u32)| *t == id && p.ids == parent.ids)
                {
                    cache.hits += 1;
                    order.push(Row::Pending(index));
                } else {
                    cache.misses += 1;
                    order.push(Row::Pending(batch.len()));
                    pending.push(id);
                    batch.push(parent.clone());
                }
            }
            if !batch.is_empty() {
                State::advance(&mut batch, &pending, || self.active().is_some()).ok()?;
                if self.capacity > 0 {
                    for child in &batch {
                        if cache.entries.len() >= self.capacity {
                            cache.entries.pop_front();
                        }
                        cache.entries.insert(child.ids.clone(), child.suffix()?);
                    }
                }
            }
            drop(cache);
            for ((slot, parent), &id) in order.into_iter().zip(group).zip(ids) {
                let child = match slot {
                    Row::Cached(suffix) => parent.restore(id, suffix),
                    Row::Pending(index) => batch[index].clone(),
                };
                self.active()?;
                scores.extend(child.sparse_scores(allowed).ok()?);
                if retain {
                    children.push(child);
                }
            }
        }
        self.active()?;
        Some((scores, children))
    }
}

impl<'a> BeamLmBackend for &Backend<'a> {
    type Kv = State<'a, 'a>;
    // Branches own their storage and release it on drop.
    fn reset_beam_pool(self) {}
    fn free_beam_slots(self) -> usize {
        usize::MAX
    }

    fn ensure_prefix_cached(self, ids: &[u32], scales: &[f32]) -> Option<(Self::Kv, Vec<f32>)> {
        self.active()?;
        if !scales.is_empty() {
            return None;
        }
        if let Some(prev) = self.prefix.borrow().as_ref().filter(|p| p.ids == ids) {
            return Some((prev.state.clone(), prev.scores.clone()));
        }
        let (_, tail) = ids.split_first()?;
        let mut state = self.model.forward(&ids[..1]).ok()?;
        for &id in tail {
            self.active()?;
            state.push(id).ok()?;
        }
        self.active()?;
        let scores = state.prefix_scores();
        self.active()?;
        self.prefix.replace(Some(Prefix {
            ids: ids.to_vec(),
            state: state.clone(),
            scores: scores.clone(),
        }));
        Some((state, scores))
    }

    fn step_beams_gather_lps(
        self,
        parents: &[&Self::Kv],
        tokens: &[u32],
        allowed: &[u32],
        scales: &[f32],
    ) -> Option<(Vec<f32>, Vec<Self::Kv>)> {
        if !scales.is_empty() {
            return None;
        }
        self.step(parents, tokens, allowed, true)
    }
    fn step_beams_gather_lps_no_kv(
        self,
        parents: &[&Self::Kv],
        tokens: &[u32],
        allowed: &[u32],
        scales: &[f32],
    ) -> Option<Vec<f32>> {
        if !scales.is_empty() {
            return None;
        }
        self.step(parents, tokens, allowed, false).map(|r| r.0)
    }
}

impl std::fmt::Debug for Backend<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backend").finish_non_exhaustive()
    }
}
