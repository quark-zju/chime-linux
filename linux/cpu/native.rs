//! Single-connection Fcitx worker. Stdin/stdout can also be a systemd socket.
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use chime_cpu::{Backend, Model};
use chime_neural::{
    BeamCancelToken, BeamSearchConfig, ChannelConfig, CompactVocab, RouteADecodeRequest,
    TokenPinyinIndex,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Request {
    session_id: u64,
    generation_id: u64,
    #[serde(flatten)]
    decode: RouteADecodeRequest,
    beam: BeamSearchConfig,
    channel: ChannelConfig,
    incomplete: bool,
}

#[derive(Deserialize)]
struct Envelope {
    id: u64,
    request: Command,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Command {
    Decode(Box<Request>),
    Control(Control),
    Reset,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Control {
    Expedite,
}

struct Job {
    id: u64,
    seq: u64,
    start: Instant,
    due: Instant,
    request: Box<Request>,
}

#[derive(Default)]
struct Slot {
    session: Option<u64>,
    pending: Option<Job>,
    // Never coalesce away a privacy boundary, even on A -> B -> A.
    clear: bool,
    closed: bool,
}

#[derive(Default)]
struct Inbox {
    seq: AtomicU64,
    slot: Mutex<Slot>,
    wake: Condvar,
}

impl Inbox {
    fn submit(&self, message: Envelope) {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let start = Instant::now();
        match message.request {
            Command::Control(Control::Expedite) => {
                if let Some(job) = &mut slot.pending
                    && job.id == message.id
                {
                    job.due = job.start;
                }
            }
            Command::Reset => {
                self.seq.fetch_add(1, Ordering::AcqRel);
                slot.session = None;
                slot.pending = None;
                slot.clear = true;
            }
            Command::Decode(request) => {
                let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
                slot.clear |= slot.session != Some(request.session_id);
                slot.session = Some(request.session_id);
                let due = if request.incomplete {
                    start + Duration::from_millis(150)
                } else {
                    start
                };
                slot.pending = Some(Job {
                    id: message.id,
                    seq,
                    start,
                    due,
                    request,
                });
            }
        }
        self.wake.notify_one();
    }

    fn close(&self) {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.seq.fetch_add(1, Ordering::AcqRel);
        slot.closed = true;
        slot.pending = None;
        self.wake.notify_one();
    }

    fn next(&self, backend: &mut Backend<'_>) -> Option<Job> {
        let mut slot = self.slot.lock().ok()?;
        loop {
            if slot.closed {
                return None;
            }
            if slot.clear {
                backend.clear();
                slot.clear = false;
            }
            slot = if let Some(job) = &slot.pending {
                let delay = job.due.saturating_duration_since(Instant::now());
                if delay.is_zero() {
                    return slot.pending.take();
                }
                self.wake.wait_timeout(slot, delay).ok()?.0
            } else {
                self.wake.wait(slot).ok()?
            };
        }
    }

    fn read(&self, mut input: impl BufRead) -> io::Result<()> {
        loop {
            let mut line = Vec::new();
            if input
                .by_ref()
                .take(1024 * 1024)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Ok(());
            }
            if line.last() != Some(&b'\n') {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if let Ok(envelope) = serde_json::from_slice(&line) {
                self.submit(envelope);
            }
        }
    }
}

fn run() -> Result<()> {
    let dir = if let Some(path) = std::env::var_os("CHIME_CPU_MODEL") {
        PathBuf::from(path)
    } else {
        let mut path = std::env::current_exe()?;
        ensure!(path.pop() && path.pop() && path.pop());
        path.join("share/chime/neural")
    };
    let data = fs::read(dir.join("model.safetensors"))?;
    let model = Model::load(&fs::read(dir.join("config.json"))?, &data)?;
    let tokens: Vec<String> = serde_json::from_slice(&fs::read(dir.join("vocab.json"))?)?;
    let vocab = CompactVocab::from_tokens(&tokens);
    let index = TokenPinyinIndex::load_from_dir(&dir, tokens)?;
    let inbox = std::sync::Arc::new(Inbox::default());
    let reader = inbox.clone();
    std::thread::spawn(move || {
        let _ = reader.read(io::stdin().lock());
        reader.close();
    });
    let mut backend = Backend::new(&model, None);
    let mut output = io::stdout().lock();
    while let Some(job) = inbox.next(&mut backend) {
        let cancel = BeamCancelToken::new(&inbox.seq, job.seq);
        backend.set_cancel(Some(cancel));
        let r = job.request;
        let candidates = chime_neural::cpu::decode(
            &backend, &vocab, &index, &r.decode, r.beam, r.channel, cancel,
        );
        if cancel.is_cancelled() {
            continue;
        }
        let response = json!({"id":job.id,"result":{
            "session_id":r.session_id, "generation_id":r.generation_id,
            "keys":r.decode.raw_input, "candidates":candidates,
            "elapsed_ms":job.start.elapsed().as_millis()
        }});
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

fn main() {
    // Never log request text, model paths or panic payloads to the user journal.
    std::panic::set_hook(Box::new(|_| std::process::exit(1)));
    if run().is_err() {
        eprintln!("chime CPU worker stopped");
        std::process::exit(1);
    }
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
