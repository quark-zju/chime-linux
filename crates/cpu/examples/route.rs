//! Offline Route A and incremental replay for the native keyboard model.
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use chime_cpu::{Backend, Model};
use chime_neural::{
    BeamCancelToken, BeamSearchConfig, ChannelConfig, CompactVocab, ScoringMode, TokenPinyinIndex,
    beam_decoder::decode_constrained_beam_with_backend,
};
use chime_phonetics::{FuzzyConfig, ShuangpinScheme};

fn send_keys(tx: &mpsc::Sender<(usize, Instant)>, seq: &AtomicU64, len: usize, ms: u64) {
    for i in 1..=len {
        if i > 1 {
            thread::sleep(Duration::from_millis(ms));
        }
        let now = Instant::now();
        seq.store(i as u64, Ordering::Release);
        if tx.send((i, now)).is_err() {
            break;
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().context("missing model directory")?);
    let input = args.next().context("missing keys")?;
    ensure!(input.is_ascii() && !input.is_empty(), "expected ASCII keys");
    let context = args.next().unwrap_or_default();
    let data = fs::read(dir.join("model.safetensors"))?;
    let model = Model::load(&fs::read(dir.join("config.json"))?, &data)?;
    let replay = args.next().map(|ms| ms.parse::<u64>()).transpose()?;
    let capacity = args
        .next()
        .map(|n| n.parse::<usize>())
        .transpose()?
        .unwrap_or(256);
    let sequence = AtomicU64::new(0);
    let mut backend = Backend::new(&model, None).with_capacity(capacity);
    let tokens: Vec<String> = serde_json::from_slice(&fs::read(dir.join("vocab.json"))?)?;
    let vocab = CompactVocab::from_tokens(&tokens);
    let index = TokenPinyinIndex::load_from_dir(&dir, tokens)?;
    let channel = ChannelConfig::default();
    let entities = vocab.prepare_dynamic_entities(channel, &[]);
    let start = Instant::now();
    let prefix = context_tokens(&vocab, &context);
    let closure: Vec<_> = ["。", "，", "？", "！"]
        .into_iter()
        .filter_map(|p| vocab.token_id(p))
        .collect();
    let scheme = if replay.is_some() {
        ShuangpinScheme::Microsoft
    } else {
        ShuangpinScheme::Full
    };
    let decode = |backend: &Backend<'_>, input: &str, cancel| {
        decode_constrained_beam_with_backend(
            backend,
            &index,
            &context,
            "",
            &prefix,
            &[],
            &closure,
            1.05,
            input,
            scheme,
            FuzzyConfig::default(),
            true,
            ScoringMode::ClosedSentence,
            if input.len() > 32 { 4 } else { 6 },
            false,
            None,
            &entities,
            cancel,
            BeamSearchConfig::default(),
            channel,
        )
    };
    if let Some(ms) = replay {
        let (tx, rx) = mpsc::channel();
        let result = thread::scope(|scope| -> Result<_> {
            let len = input.len();
            let seq = &sequence;
            scope.spawn(move || send_keys(&tx, seq, len, ms));
            for (i, at) in rx {
                let cancel = BeamCancelToken::new(&sequence, i as u64);
                if cancel.is_cancelled() {
                    continue;
                }
                backend.set_cancel(Some(cancel));
                let before = backend.cache_stats();
                let out = decode(&backend, &input[..i], Some(cancel));
                if i == len {
                    let latency = at.elapsed();
                    ensure!(!out.is_empty(), "empty final beam");
                    let (hits, misses, entries) = backend.cache_stats();
                    let final_hits = hits - before.0;
                    let final_misses = misses - before.1;
                    eprintln!(
                        "keys={input} capacity={capacity} hits={hits} misses={misses} \
                         entries={entries} last={final_hits}/{final_misses} final={latency:?}"
                    );
                    return Ok(out);
                }
            }
            anyhow::bail!("missing last key")
        })?;
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    let out = decode(&backend, &input, None);
    eprintln!("search {:?}", start.elapsed());
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}

fn context_tokens(vocab: &CompactVocab, context: &str) -> Vec<u32> {
    let mut bounded: String = context
        .trim()
        .chars()
        .rev()
        .take(96)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if bounded.is_empty() {
        bounded.push('，');
    }
    if !bounded.starts_with('。') {
        bounded.insert(0, '。');
    }
    let mut prefix = vocab.encode(&bounded, false);
    prefix.retain(|&id| Some(id) != vocab.token_id("<unk>"));
    prefix
}
