//! Shared exact-channel alignment and fusion of lexicon proposals.
use chime_phonetics::{FuzzyConfig, ShuangpinScheme};

use crate::{
    BeamSearchConfig, ChannelConfig, CompactVocab, NeuralBeamCandidate, ScoringMode,
    TokenPinyinIndex, beam_decoder, pinyin_trie,
};

/// Stage 1 hypotheses missing from the neural beam and eligible for LM scoring.
#[derive(Debug)]
pub struct Stage1Proposals {
    rows: Vec<(String, f32, bool)>,
    consumed: usize,
    /// Scoring mode including the original short-context exemption.
    pub mode: ScoringMode,
}

impl Stage1Proposals {
    /// Align candidates against exact, mixed-abbreviation and neighbor lattices.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    #[must_use]
    pub fn prepare(
        vocab: &CompactVocab,
        index: Option<&TokenPinyinIndex>,
        ch_cfg: ChannelConfig,
        bcfg: BeamSearchConfig,
        left_context: &str,
        raw_input: &str,
        scheme: ShuangpinScheme,
        fuzzy: FuzzyConfig,
        mode: ScoringMode,
        extra_stage1_candidates: &[(String, f32, bool)],
        ncands: &[NeuralBeamCandidate],
    ) -> Self {
        let mut to_score: Vec<(String, f32, bool)> = Vec::new();

        let mut primary_lattice: Option<Vec<Vec<pinyin_trie::TokenEdge>>> = None;
        let mut neighbor_lattice: Option<Vec<Vec<pinyin_trie::TokenEdge>>> = None;
        let mut mixed_jp_lattice: Option<Vec<Vec<pinyin_trie::TokenEdge>>> = None;
        let is_canonical_raw = chime_phonetics::can_segment_exact(&raw_input.to_ascii_lowercase());
        let has_vowel_pinyin = raw_input.bytes().any(|b| {
            matches!(
                b.to_ascii_lowercase(),
                b'a' | b'e' | b'i' | b'o' | b'u' | b'v'
            )
        });
        let unk = vocab.unk_token;
        for (txt, fallback_chan, fallback_exact) in extra_stage1_candidates {
            if ncands.iter().any(|c| c.text == *txt)
                || to_score.iter().any(|(existing, _, _)| existing == txt)
            {
                continue;
            }
            let aligned = index.and_then(|idx| {
                let prim = primary_lattice.get_or_insert_with(|| {
                    idx.build_token_lattice_with_config(raw_input, scheme, fuzzy, false, ch_cfg)
                });
                if let Some(res) = idx.exact_channel_cost_with_lattice(raw_input, txt, prim) {
                    return Some(res);
                }
                if scheme == ShuangpinScheme::Full && !is_canonical_raw {
                    let jp = mixed_jp_lattice.get_or_insert_with(|| {
                        idx.build_token_lattice_with_config(
                            raw_input,
                            scheme,
                            fuzzy,
                            false,
                            pinyin_trie::ChannelConfig {
                                allow_mixed_jianpin: true,
                                ..ch_cfg
                            },
                        )
                    });
                    if let Some(res) = idx.exact_channel_cost_with_lattice(raw_input, txt, jp) {
                        return Some(res);
                    }
                }
                if scheme == ShuangpinScheme::Full {
                    let neigh = neighbor_lattice.get_or_insert_with(|| {
                        idx.build_token_lattice_with_config(
                            raw_input,
                            scheme,
                            fuzzy,
                            false,
                            pinyin_trie::ChannelConfig {
                                enable_canonical_neighbor_typos: true,
                                canonical_neighbor_window: None,
                                ..ch_cfg
                            },
                        )
                    });
                    return idx.exact_channel_cost_with_lattice(raw_input, txt, neigh);
                }
                None
            });
            let (chan_cost, is_exact) = if let Some(res) = aligned {
                res
            } else {
                // Skip unaligned non-exact Stage-1 proposals (`Fuzzy`/`TypoCorrected` like
                // `nanning -> 南京`) that neither `primary_lattice` nor `neighbor_lattice`
                // accepted, as well as standalone single-char archaic/bound ghost readings from
                // `core.imedict` (`kuai -> 会`, `ji -> 给`) that `token_pinyin.json` excluded,
                // while keeping multi-char Stage-1 exact compounds (`会计`, `便宜`, `给予`) intact!
                let is_single_cjk = txt.chars().count() == 1
                    && txt.chars().all(|c| ('\u{4E00}'..='\u{9FA5}').contains(&c));
                let all_in_vocab = !vocab.encode(txt, false).contains(&unk);
                if !ncands.is_empty()
                    && all_in_vocab
                    && (!*fallback_exact || (has_vowel_pinyin && is_single_cjk))
                {
                    continue;
                }
                (*fallback_chan, *fallback_exact)
            };
            to_score.push((txt.clone(), chan_cost, is_exact));
        }

        let lower_raw = raw_input.to_ascii_lowercase();
        let is_single_syl = scheme == ShuangpinScheme::Full
            && !raw_input.contains('\'')
            && chime_phonetics::is_valid_syllable(&lower_raw);
        let eff_mode = if is_single_syl
            || (!left_context.trim().is_empty()
                && raw_input.len() <= bcfg.contextual_short_phrase_max_bytes)
        {
            ScoringMode::OpenContextual
        } else {
            mode
        };

        Self {
            rows: to_score,
            consumed: raw_input.len(),
            mode: eff_mode,
        }
    }
    /// Candidate surfaces in expected log-probability order.
    #[must_use]
    pub fn texts(&self) -> Vec<String> {
        self.rows.iter().map(|(s, _, _)| s.clone()).collect()
    }

    /// Combine scores with channel costs and apply the common repetition and pronoun rules.
    pub fn merge(self, left_context: &str, lps: Vec<f32>, ncands: &mut Vec<NeuralBeamCandidate>) {
        let mut extra_scored: Vec<NeuralBeamCandidate> = Vec::new();
        for ((txt, chan_cost, is_exact), lp) in self.rows.into_iter().zip(lps) {
            if lp.is_finite() {
                extra_scored.push(NeuralBeamCandidate {
                    text: txt,
                    score: lp + chan_cost,
                    lm_log_prob: lp,
                    channel_cost: chan_cost,
                    is_exact,
                    consumed_bytes: self.consumed,
                });
            }
        }
        if !extra_scored.is_empty() {
            // Apply the same Cache-LM left-context repetition prior to Stage-1 proposals so
            // Route A and Stage-1 candidates compete on an identical Bayesian manifold!
            beam_decoder::apply_left_context_cache_bonus(left_context, &mut extra_scored);
            ncands.extend(extra_scored);
            ncands.sort_by(|a, b| b.score.total_cmp(&a.score));
            beam_decoder::apply_pronoun_symmetry(left_context, ncands);
        }
    }
}
