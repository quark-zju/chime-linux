//! Shared keyboard decoder messages for platform workers.
use chime_phonetics::{FuzzyConfig, ShuangpinScheme};

use crate::{NeuralBeamCandidate, ScoringMode};

/// Request for Route A (Pinyin-constrained autoregressive neural beam search + exact-lexicon
/// Bayesian fusion) dispatched to the dedicated Metal GPU actor thread.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RouteADecodeRequest {
    /// Active `macOS` host application bundle identifier (for `Multi-LoRA` dynamic routing).
    pub app_bundle_id: String,
    /// Left context string before the cursor.
    #[serde(rename = "context")]
    pub left_context: String,
    /// Raw preedit keystroke buffer.
    #[serde(rename = "keys")]
    pub raw_input: String,
    /// Active keyboard scheme (`Full` or Shuangpin).
    pub scheme: ShuangpinScheme,
    /// Active fuzzy Pinyin configuration.
    pub fuzzy: FuzzyConfig,
    /// Whether to apply Pangu spacing around English tokens.
    pub pangu_spacing: bool,
    /// Scoring mode (`ClosedSentence` vs `OpenContextual`).
    pub scoring_mode: ScoringMode,
    /// Autoregressive beam width (typically `8`).
    pub beam_width: usize,
    /// Optional full-span Stage-1 lexicon / `.imepack` / fuzzy / typo proposals `(surface,
    /// acoustic_channel_cost, is_exact)` scored strictly on the exact same Bayesian
    /// `log P_LM(Y | C) + channel_cost` scale (zero static unigram bias).
    pub extra_stage1_candidates: Vec<(String, f32, bool)>,
    /// Recently committed cross-window session entities (`2..=6` chars, RAM-only) boosted cleanly
    /// on exact-pinyin matches without polluting Transformer `left_context`.
    pub session_entities: Vec<String>,
    /// Personal/session entities `(compact_pinyin, surface, boost)` injected directly as
    /// multi-token span edges inside Route A neural beam search so rare names and project
    /// codenames survive early pruning inside long sentences.
    pub dynamic_entities: Vec<(String, String, f32)>,
}

/// Completed asynchronous Route A neural beam decode delivered back to the session coordinator
/// whenever a keystroke's GPU beam search exceeds the frame-0 synchronous budget.
#[derive(Debug, Clone)]
pub struct RouteAResult {
    /// Target session ID.
    pub session_id: u64,
    /// Monotonic keystroke generation ID.
    pub generation_id: u64,
    /// Ranked Route A neural beam candidates.
    pub candidates: Vec<NeuralBeamCandidate>,
    /// End-to-end elapsed time in milliseconds since `dispatched_at`.
    pub elapsed_ms: u64,
    /// True when this result came from the Phase-2 Tier-2 reranker upgrade rather than Phase-1
    /// Tier-1 Route A (`RFC-64 M0.7`).
    pub is_tier2: bool,
}
