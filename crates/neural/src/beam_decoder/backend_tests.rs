use super::*;
use crate::pinyin_trie::tests::test_index;

#[derive(Clone, Debug)]
struct MockKv(Vec<u32>);

impl BeamKv for MockKv {
    fn estimated_suffix_bytes(&self) -> usize {
        self.0.len() * size_of::<u32>()
    }
}

#[derive(Default)]
struct MockModel<'a> {
    resets: std::cell::Cell<usize>,
    steps: std::cell::Cell<usize>,
    cancel_on_step: Option<&'a AtomicU64>,
}

impl MockModel<'_> {
    fn scores(path: &[u32], ids: impl IntoIterator<Item = u32>) -> Vec<f32> {
        ids.into_iter()
            .map(|id| match (path.first(), path.last(), id) {
                (_, Some(6), 7) | (_, Some(7), 1) => -0.25,
                (Some(9), _, 0) => -1.0,
                (_, _, 0..=3 | 6 | 7) => -0.5,
                _ => -6.0,
            })
            .collect()
    }
}

impl BeamLmBackend for &MockModel<'_> {
    type Kv = MockKv;

    fn reset_beam_pool(self) {
        self.resets.set(self.resets.get() + 1);
    }

    fn free_beam_slots(self) -> usize {
        usize::MAX
    }

    fn ensure_prefix_cached(self, prefix_ids: &[u32], _: &[f32]) -> Option<(Self::Kv, Vec<f32>)> {
        Some((
            MockKv(prefix_ids.to_vec()),
            MockModel::scores(prefix_ids, 0..10),
        ))
    }

    fn step_beams_gather_lps(
        self,
        parents: &[&Self::Kv],
        next_tokens: &[u32],
        allowed_ids: &[u32],
        _: &[f32],
    ) -> Option<(Vec<f32>, Vec<Self::Kv>)> {
        assert_eq!(parents.len(), next_tokens.len());
        self.steps.set(self.steps.get() + parents.len());
        let mut scores = Vec::new();
        let mut children = Vec::new();
        for (parent, token) in parents.iter().zip(next_tokens) {
            let mut child = (*parent).clone();
            child.0.push(*token);
            scores.extend(MockModel::scores(&child.0, allowed_ids.iter().copied()));
            children.push(child);
        }
        if let Some(seq) = self.cancel_on_step {
            seq.fetch_add(1, Ordering::Release);
        }
        Some((scores, children))
    }

    fn step_beams_gather_lps_no_kv(
        self,
        parents: &[&Self::Kv],
        next_tokens: &[u32],
        allowed_ids: &[u32],
        scales: &[f32],
    ) -> Option<Vec<f32>> {
        self.step_beams_gather_lps(parents, next_tokens, allowed_ids, scales)
            .map(|(scores, _)| scores)
    }
}

fn decode_mock(
    model: &MockModel<'_>,
    idx: &TokenPinyinIndex,
    input: &str,
    context: &str,
    cache: Option<&mut BeamSearchCache<MockKv>>,
    cancel: Option<BeamCancelToken<'_>>,
) -> Vec<NeuralBeamCandidate> {
    decode_constrained_beam_with_backend(
        model,
        idx,
        context,
        "",
        if context.is_empty() { &[8] } else { &[9] },
        &[],
        &[],
        0.0,
        input,
        ShuangpinScheme::Full,
        FuzzyConfig::default(),
        true,
        ScoringMode::OpenContextual,
        8,
        false,
        cache,
        &[],
        cancel,
        BeamSearchConfig::default(),
        ChannelConfig::default(),
    )
}

#[test]
fn route_a_scores_multi_token_mixed_input_with_context() {
    let model = MockModel::default();
    let idx = test_index();
    let out = decode_mock(&model, &idx, "zaivscodeli", "", None, None);
    assert_eq!(out[0].text, "在 VSCode 里");
    assert_eq!(out[0].consumed_bytes, 11);
    assert!((out[0].lm_log_prob - (-1.5)).abs() < 1e-6);
    assert!(model.steps.get() > 1);
    let contextual = decode_mock(&model, &idx, "zaivscodeli", "前文", None, None);
    assert_eq!(contextual[0].text, out[0].text);
    assert!((contextual[0].lm_log_prob - (-2.0)).abs() < 1e-6);
}

#[test]
fn route_a_incremental_matches_fresh_and_resets_for_context_change() {
    let model = MockModel::default();
    let idx = test_index();
    let mut cache = BeamSearchCache::default();
    let initial = "zailiyongbazaili";
    let append = "zailiyongbazailiba";
    assert!(!decode_mock(&model, &idx, initial, "", Some(&mut cache), None).is_empty());
    model.steps.set(0);
    let incremental = decode_mock(&model, &idx, append, "", Some(&mut cache), None);
    let incremental_steps = model.steps.get();
    assert_eq!(model.resets.get(), 1);
    model.steps.set(0);
    let fresh = decode_mock(&model, &idx, append, "", None, None);
    assert!(model.steps.get() > incremental_steps);
    assert!(!fresh.is_empty());
    assert_eq!(incremental.len(), fresh.len());
    for (cached, fresh) in incremental.iter().zip(&fresh) {
        assert_eq!(cached.text, fresh.text);
        assert_eq!(cached.score.to_bits(), fresh.score.to_bits());
    }
    assert!(!decode_mock(&model, &idx, append, "前文", Some(&mut cache), None).is_empty());
    assert_eq!(model.resets.get(), 3);
}

#[test]
fn route_a_stops_after_backend_step_is_superseded() {
    let seq = AtomicU64::new(0);
    let model = MockModel {
        cancel_on_step: Some(&seq),
        ..Default::default()
    };
    let idx = test_index();
    let cancel = BeamCancelToken::new(&seq, 0);
    let out = decode_mock(&model, &idx, "zailiyongba", "", None, Some(cancel));
    assert!(out.is_empty());
    assert_eq!(seq.load(Ordering::Acquire), 1);
    assert!(model.steps.get() > 0);
}
