//! Emit a JSON trace for a keyboard prefix, candidate set and sibling branches.
use std::{
    env, fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use chime_cpu::{Backend, Model, State};
use chime_neural::{BeamCancelToken, beam_decoder::BeamLmBackend};
use serde_json::{Value, json};

fn snapshot(state: &State<'_, '_>, ids: &[u32]) -> Result<Value> {
    Ok(json!({
        "hidden": state.hidden(),
        "sparse": state.sparse_scores(ids)?,
        "kv":state.last_kv().collect::<Vec<_>>()
    }))
}

// Cross a batch boundary with repeated parents, unequal depths and a short tail.
fn check_batch(model: &Model<'_>, root: &State<'_, '_>, ids: &[u32], gather: &[u32]) -> Result<()> {
    let seq = AtomicU64::new(0);
    let mut backend = Backend::new(model, Some(BeamCancelToken::new(&seq, 0)));
    let mut longer = root.clone();
    longer.push(ids[0])?;
    let parents: Vec<_> = [root, &longer, root].into_iter().cycle().take(19).collect();
    let tokens: Vec<_> = ids
        .iter()
        .take(4)
        .copied()
        .cycle()
        .take(parents.len())
        .collect();
    let (scores, states) = backend
        .step_beams_gather_lps(&parents, &tokens, gather, &[])
        .context("batch failed")?;
    ensure!(states.len() == parents.len(), "missing branches");
    let mut expected = Vec::new();
    for ((parent, id), state) in parents.iter().zip(&tokens).zip(states) {
        let mut serial = (*parent).clone();
        serial.push(*id)?;
        ensure!(
            serial.hidden() == state.hidden() && serial.last_kv().eq(state.last_kv()),
            "batch drift"
        );
        expected.extend(serial.sparse_scores(gather)?);
    }
    ensure!(scores == expected, "batch scores");
    let (hits, misses, entries) = backend.cache_stats();
    ensure!(
        hits + misses == 19 && entries == misses && hits > 0,
        "deduplication"
    );
    ensure!(
        backend.step_beams_gather_lps_no_kv(&parents, &tokens, gather, &[]) == Some(expected),
        "terminal scores"
    );
    ensure!(
        backend.cache_stats() == (hits + 19, misses, entries),
        "terminal cache miss"
    );
    seq.store(1, Ordering::Release);
    ensure!(
        backend
            .step_beams_gather_lps(&parents, &tokens, gather, &[])
            .is_none(),
        "ignored cancellation"
    );
    backend.set_cancel(Some(BeamCancelToken::new(&seq, 1)));
    let reversed: Vec<_> = gather.iter().copied().rev().collect();
    let (new_scores, children) = backend
        .step_beams_gather_lps(&[root], &[ids[0]], &reversed, &[])
        .context("reuse after cancellation")?;
    ensure!(
        new_scores == longer.sparse_scores(&reversed)?,
        "stale scores"
    );
    ensure!(
        children[0].hidden() == longer.hidden() && children[0].last_kv().eq(longer.last_kv()),
        "invalid restored state"
    );
    ensure!(backend.cache_stats().1 == misses, "lost completed work");
    backend.clear();
    ensure!(backend.cache_stats() == (0, 0, 0), "cache not cleared");
    let small = backend.with_capacity(1);
    for parent in [root, &longer, root] {
        small
            .step_beams_gather_lps_no_kv(&[parent], &[ids[0]], &[], &[])
            .context("eviction")?;
    }
    ensure!(small.cache_stats() == (0, 3, 1), "incorrect eviction");
    Ok(())
}

fn main() -> Result<()> {
    let directory = PathBuf::from(env::args_os().nth(1).context("expected neural directory")?);
    let case: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let tokens = |key: &str| serde_json::from_value::<Vec<u32>>(case[key].clone());
    let prefix = tokens("prefix")?;
    let gather = tokens("gather")?;
    let children = tokens("children")?;
    let next = tokens("next")?;
    ensure!(
        children.len() == next.len(),
        "each child needs one continuation"
    );
    let start = Instant::now();
    let data = fs::read(directory.join("model.safetensors"))?;
    let model = Model::load(&fs::read(directory.join("config.json"))?, &data)?;
    let load = start.elapsed();
    let before = Instant::now();
    let root = model.forward(&prefix)?;
    let forward = before.elapsed();
    let head = Instant::now();
    let scores = root.prefix_scores();
    eprintln!(
        "load {load:?}, prefill {forward:?}, head {:?}",
        head.elapsed()
    );
    check_batch(&model, &root, &prefix, &gather)?;
    let mut branches = Vec::new();
    for (child, leaf) in children.into_iter().zip(next) {
        let mut branch = root.clone();
        branch.push(child)?;
        let first = snapshot(&branch, &gather)?;
        branch.push(leaf)?;
        let mut full = prefix.clone();
        full.extend([child, leaf]);
        let independent = model.forward(&full)?;
        ensure!(
            independent.hidden() == branch.hidden() && independent.last_kv().eq(branch.last_kv()),
            "branch drift"
        );
        branches.push([first, snapshot(&branch, &gather)?]);
    }
    let trace = json!({
        "embedding":model.embedding(prefix[0])?,
        "prefix":snapshot(&root,&gather)?,
        "prefix_log_probs":scores,
        "branches":branches
    });
    serde_json::to_writer(std::io::stdout().lock(), &trace)?;
    Ok(())
}
