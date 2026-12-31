//! Headless Core + native Route A replay. Use only with a disposable profile.
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use chime_core::{ChimeEngine, CpuReply, CpuRequest, EngineResponse, KeyEvent};
use chime_cpu::{Backend, Model};
use chime_neural::{BeamCancelToken, CompactVocab, TokenPinyinIndex};
use chime_phonetics::ShuangpinScheme;

struct Job {
    seq: u64,
    due: Instant,
    request: CpuRequest,
}

fn worker(
    model: &Model<'_>,
    vocab: &CompactVocab,
    index: &TokenPinyinIndex,
    seq: &AtomicU64,
    jobs: &mpsc::Receiver<Job>,
    results: &mpsc::Sender<CpuReply>,
) {
    let mut backend = Backend::new(model, None);
    while let Ok(mut job) = jobs.recv() {
        while let Ok(newer) = jobs.recv_timeout(job.due.saturating_duration_since(Instant::now())) {
            job = newer;
        }
        let cancel = BeamCancelToken::new(seq, job.seq);
        if cancel.is_cancelled() {
            continue;
        }
        backend.set_cancel(Some(cancel));
        let before = backend.cache_stats();
        let start = Instant::now();
        let reply = job.request.run(&backend, vocab, index, cancel);
        if std::env::var_os("CHIME_TRACE").is_some() {
            let (h, m, _) = backend.cache_stats();
            eprintln!(
                "worker {} {:?} hits={} misses={} done={}",
                job.seq,
                start.elapsed(),
                h - before.0,
                m - before.1,
                reply.is_some()
            );
        }
        if let Some(reply) = reply
            && results.send(reply).is_err()
        {
            break;
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn key(ascii_char: u8) -> KeyEvent {
    KeyEvent {
        ascii_char,
        key_code: if ascii_char == b' ' { 49 } else { 0 },
        shift: false,
        has_command_or_ctrl: false,
        secure_input: false,
    }
}

fn first(response: &EngineResponse) -> Result<&str> {
    let top = response
        .candidates
        .first()
        .context("empty candidate list")?;
    Ok(&top.text)
}

struct Session<'a> {
    engine: &'a mut ChimeEngine,
    sid: u64,
    seq: &'a AtomicU64,
    jobs: mpsc::Sender<Job>,
    results: mpsc::Receiver<CpuReply>,
}

impl Session<'_> {
    fn replay(&mut self, keys: &str, interval: Duration, gap: Duration, stall: bool) -> Result<()> {
        ensure!(keys.is_ascii() && !keys.is_empty(), "expected ASCII input");
        let mut worst = Duration::ZERO;
        let mut discarded = 0;
        for (i, byte) in keys.bytes().enumerate() {
            let last = i + 1 == keys.len();
            let start = Instant::now();
            let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
            let initial = self.engine.process_key(self.sid, key(byte), now());
            ensure!(
                initial.handled && initial.committed_text.is_empty(),
                "unexpected key response"
            );
            let stage = start.elapsed();
            let request = self.engine.cpu_request(self.sid, now());
            worst = worst.max(start.elapsed());
            if std::env::var_os("CHIME_TRACE").is_some() {
                eprintln!(
                    "key {seq} stage={stage:?} plan={:?}",
                    start.elapsed().saturating_sub(stage)
                );
            }
            let pending = request.is_some();
            if let Some(request) = request {
                let delay = if last && stall {
                    Duration::from_secs(1)
                } else if request.incomplete() {
                    Duration::from_millis(150)
                } else {
                    Duration::ZERO
                };
                self.jobs
                    .send(Job {
                        seq,
                        due: start + delay,
                        request,
                    })
                    .map_err(|_| anyhow::anyhow!("worker gone"))?;
            }
            let space = start + gap;
            let deadline = if !last {
                start + interval
            } else if pending {
                space + Duration::from_millis(500)
            } else {
                space
            };
            let mut updated = None;
            while let Ok(reply) = self
                .results
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                let apply = Instant::now();
                if let Some(response) = self.engine.cpu_apply(self.sid, reply, now()) {
                    if std::env::var_os("CHIME_TRACE").is_some() {
                        eprintln!("apply {seq} {:?}", apply.elapsed());
                    }
                    updated = Some((response, start.elapsed()));
                    break;
                }
                discarded += 1;
            }
            if !last {
                thread::sleep(interval.saturating_sub(start.elapsed()));
                continue;
            }
            thread::sleep(space.saturating_duration_since(Instant::now()));
            self.seq.fetch_add(1, Ordering::AcqRel);
            let selected = updated.as_ref().map_or(&initial, |u| &u.0);
            let committed = self.engine.process_key(self.sid, key(b' '), now());
            let wait = space.elapsed();
            println!(
                "keys={keys} stage1={} max_key={worst:?} pending={pending} neural={:?} ready={:?} \
                 wait={wait:?} commit={} discarded={discarded}",
                first(&initial)?,
                updated.as_ref().map(|u| first(&u.0)).transpose()?,
                updated.as_ref().map(|u| u.1),
                committed.committed_text
            );
            ensure!(
                !committed.committed_text.is_empty()
                    && committed.committed_text == first(selected)?,
                "unexpected commit"
            );
            ensure!(pending, "expected a final neural request");
            if stall {
                ensure!(
                    updated.is_none() && space.elapsed() >= Duration::from_millis(500),
                    "expected timeout"
                );
            } else {
                ensure!(updated.is_some(), "no neural result within commit budget");
            }
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let assets = PathBuf::from(args.next().context("assets directory")?);
    let profile = PathBuf::from(args.next().context("temporary profile")?);
    let keys = args.next().context("Microsoft double pinyin")?;
    let interval = args.next().unwrap_or_else(|| "200".into()).parse()?;
    let gap = args.next().unwrap_or_else(|| "0".into()).parse()?;
    let stall = args.next().as_deref() == Some("stall");
    let started = Instant::now();
    let mut engine = ChimeEngine::with_data_dir(&profile, Some(&assets))?;
    let mut config = engine.config().clone();
    config.scheme = ShuangpinScheme::Microsoft;
    engine.update_config(config)?;
    let status = engine.status();
    println!(
        "words={} learned={} core={:?}",
        status.word_entries,
        status.learned_habits,
        started.elapsed()
    );
    ensure!(status.word_entries > 0, "no dictionary");
    if keys == "bench" {
        return benchmark_stage1(&mut engine, &profile);
    }
    let sid = engine.create_session("android.replay");
    let dir = assets.join("neural");
    let bytes = fs::read(dir.join("model.safetensors"))?;
    let model = Model::load(&fs::read(dir.join("config.json"))?, &bytes)?;
    let tokens: Vec<String> = serde_json::from_slice(&fs::read(dir.join("vocab.json"))?)?;
    let vocab = CompactVocab::from_tokens(&tokens);
    let index = TokenPinyinIndex::load_from_dir(&dir, tokens)?;
    let seq = AtomicU64::new(0);
    let (jobs, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    println!("loaded={:?}", started.elapsed());
    thread::scope(|scope| {
        let refs = (&model, &vocab, &index, &seq);
        scope.spawn(move || worker(refs.0, refs.1, refs.2, refs.3, &rx, &tx));
        Session {
            engine: &mut engine,
            sid,
            seq: &seq,
            jobs,
            results,
        }
        .replay(
            &keys,
            Duration::from_millis(interval),
            Duration::from_millis(gap),
            stall,
        )
    })?;
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|s| s.starts_with("VmRSS:") || s.starts_with("VmHWM:"))
        {
            println!("{line}");
        }
    }
    engine.destroy_session(sid);
    println!("learned={}", engine.status().learned_habits);
    Ok(())
}

// No sleeps or model work here. Keep a candidate digest input for A/B comparisons.
fn benchmark_stage1(engine: &mut ChimeEngine, profile: &std::path::Path) -> Result<()> {
    for pass in 0..6 {
        let mut total = Duration::ZERO;
        let mut worst = Duration::ZERO;
        let mut pages = Vec::new();
        for keys in ["nihk", "jntmtmqi", "jntmtmqivfbuco", "niiifjlemzyb"] {
            let sid = engine.create_session("android.replay");
            for b in keys.bytes() {
                let started = Instant::now();
                let response = engine.process_key(sid, key(b), now());
                let latency = started.elapsed();
                total += latency;
                worst = worst.max(latency);
                pages.push(response.candidates);
            }
            engine.destroy_session(sid);
        }
        fs::write(profile.join("pages.json"), serde_json::to_vec(&pages)?)?;
        println!("pass={pass} total={total:?} worst={worst:?}");
    }
    Ok(())
}
