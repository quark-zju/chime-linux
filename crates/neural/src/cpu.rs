//! Shared CPU Route A search for in-process and external workers.
use crate::{
    BeamCancelToken, BeamSearchConfig, ChannelConfig, CompactVocab, NeuralBeamCandidate,
    RouteADecodeRequest, ScoringMode, Stage1Proposals, TokenPinyinIndex,
    apply_session_entity_bonus,
    beam_decoder::{BeamLmBackend, decode_constrained_beam_with_backend},
};

/// Decode one Core request, including dynamic entities and Stage 1 proposals.
pub fn decode<B: BeamLmBackend>(
    backend: B,
    vocab: &CompactVocab,
    index: &TokenPinyinIndex,
    request: &RouteADecodeRequest,
    beam: BeamSearchConfig,
    channel: ChannelConfig,
    cancel: BeamCancelToken<'_>,
) -> Vec<NeuralBeamCandidate> {
    let input = &request.raw_input;
    let context = &request.left_context;
    let entities = vocab.prepare_dynamic_entities(channel, &request.dynamic_entities);
    let bounded = crate::format_lm_left_context(context, 96, "。，");
    let mut prefix = vocab.encode(&bounded, false);
    prefix.retain(|&id| Some(id) != vocab.token_id("<unk>"));
    let closure: Vec<_> = ["。", "，", "？", "！"]
        .into_iter()
        .filter_map(|p| vocab.token_id(p))
        .collect();
    let mut out = decode_constrained_beam_with_backend(
        backend,
        index,
        context,
        &request.app_bundle_id,
        &prefix,
        &[],
        &closure,
        1.05,
        input,
        request.scheme,
        request.fuzzy,
        request.pangu_spacing,
        request.scoring_mode,
        request.beam_width,
        false,
        None,
        &entities,
        Some(cancel),
        beam,
        channel,
    );

    if !request.extra_stage1_candidates.is_empty() && !cancel.is_cancelled() {
        let proposals = Stage1Proposals::prepare(
            vocab,
            Some(index),
            channel,
            beam,
            context,
            input,
            request.scheme,
            request.fuzzy,
            request.scoring_mode,
            &request.extra_stage1_candidates,
            &out,
        );
        let texts = proposals.texts();
        let punct = if proposals.mode == ScoringMode::ClosedSentence {
            closure.as_slice()
        } else {
            &[]
        };
        if !texts.is_empty()
            && let Some(scores) = score_proposals(backend, vocab, &prefix, &texts, punct)
        {
            proposals.merge(context, scores, &mut out);
        }
    }
    apply_session_entity_bonus(&request.session_entities, &mut out);
    out
}

/// Score the first token from exact prefix logits and gather subsequent token
/// and terminal punctuation scores in shared batches, as in the Metal worker.
fn score_proposals(
    backend: impl BeamLmBackend,
    vocab: &CompactVocab,
    prefix: &[u32],
    texts: &[String],
    closure: &[u32],
) -> Option<Vec<f32>> {
    let (root, initial) = backend.ensure_prefix_cached(prefix, &[])?;
    let unk = vocab.token_id("<unk>");
    let mut scores = vec![f32::NEG_INFINITY; texts.len()];
    let mut active = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        let ids = vocab.encode(text, false);
        if ids.is_empty() || ids.iter().any(|&id| Some(id) == unk) {
            continue;
        }
        scores[i] = *initial.get(ids[0] as usize)?;
        if ids.len() > 1 || !closure.is_empty() {
            active.push((i, ids, root.clone()));
        }
    }
    let mut step = 0;
    while !active.is_empty() {
        let mut allowed = closure.to_vec();
        let mut parents = Vec::new();
        let mut tokens = Vec::new();
        for (_, ids, parent) in &active {
            parents.push(parent);
            tokens.push(ids[step]);
            if let Some(&next) = ids.get(step + 1) {
                allowed.push(next);
            }
        }
        let (lps, children) = backend.step_beams_gather_lps(&parents, &tokens, &allowed, &[])?;
        let mut pending = Vec::new();
        for (((i, ids, _), child), row) in active
            .into_iter()
            .zip(children)
            .zip(lps.chunks_exact(allowed.len()))
        {
            if let Some(&next) = ids.get(step + 1) {
                scores[i] += row[allowed.iter().position(|&id| id == next)?];
                if step + 2 < ids.len() || !closure.is_empty() {
                    pending.push((i, ids, child));
                }
            } else {
                let tail = &row[..closure.len()];
                let max = tail.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                if max.is_finite() {
                    let sum: f32 = tail.iter().map(|x| (x - max).exp()).sum();
                    scores[i] += 1.05 * (max + sum.max(1e-12).ln()).clamp(-9.5, 0.0);
                }
            }
        }
        active = pending;
        step += 1;
    }
    Some(scores)
}
