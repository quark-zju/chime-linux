//! Android keyboard session. JNI calls are serialized on one managed thread.
mod settings;

use std::{
    cell::RefCell,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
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
    number: u64,
    due: Instant,
    request: CpuRequest,
}
struct Keyboard {
    root: PathBuf,
    engine: ChimeEngine,
    sid: u64,
    seq: Arc<AtomicU64>,
    jobs: mpsc::Sender<Job>,
    replies: mpsc::Receiver<CpuReply>,
    pending: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Keyboard {
    fn open(root: &Path, app: &str, scheme: Option<ShuangpinScheme>) -> Result<Self> {
        let mut engine = {
            let _guard = settings::CONFIG_ACCESS
                .lock()
                .map_err(|_| anyhow::anyhow!("config lock"))?;
            let mut engine = ChimeEngine::with_data_dir(&settings::profile(root), Some(root))?;
            if let Some(scheme) = scheme
                && engine.config().scheme != scheme
            {
                let mut config = engine.config().clone();
                config.scheme = scheme;
                engine.update_config(config)?;
            }
            engine
        };
        ensure!(engine.status().word_entries > 0, "missing dictionary");
        let sid = engine.create_session(app);
        let dir = root.join("neural");
        let tokens: Vec<String> = serde_json::from_slice(&fs::read(dir.join("vocab.json"))?)?;
        let vocab = CompactVocab::from_tokens(&tokens);
        let index = TokenPinyinIndex::load_from_dir(&dir, tokens)?;
        let bytes = fs::read(dir.join("model.safetensors"))?;
        let config = fs::read(dir.join("config.json"))?;
        let seq = Arc::new(AtomicU64::new(0));
        let latest = seq.clone();
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, replies) = mpsc::channel();
        let (ready, wait) = mpsc::channel();
        thread::Builder::new()
            .name("chime-route".into())
            .spawn(move || {
                let Ok(model) = Model::load(&config, &bytes) else {
                    return;
                };
                let mut backend = Backend::new(&model, None);
                if ready.send(()).is_err() {
                    return;
                }
                while let Ok(mut job) = rx.recv() {
                    while let Ok(next) =
                        rx.recv_timeout(job.due.saturating_duration_since(Instant::now()))
                    {
                        job = next;
                    }
                    let cancel = BeamCancelToken::new(&latest, job.number);
                    if cancel.is_cancelled() {
                        continue;
                    }
                    backend.set_cancel(Some(cancel));
                    if let Some(reply) = job.request.run(&backend, &vocab, &index, cancel)
                        && tx.send(reply).is_err()
                    {
                        break;
                    }
                }
            })?;
        wait.recv().context("model initialization failed")?;
        Ok(Self {
            root: root.to_path_buf(),
            engine,
            sid,
            seq,
            jobs,
            replies,
            pending: false,
        })
    }

    fn reload_profile(&mut self, root: &Path) -> Result<()> {
        ensure!(self.root == root, "keyboard profile mismatch");
        let old_config = self.engine.config().clone();
        {
            let _guard = settings::CONFIG_ACCESS
                .lock()
                .map_err(|_| anyhow::anyhow!("config lock"))?;
            self.engine.reload_config()?;
        }
        if *self.engine.config() != old_config {
            self.seq.fetch_add(1, Ordering::AcqRel);
            self.pending = false;
            self.engine.reset_session(self.sid);
        }
        self.engine.reload_user_habits().map_err(anyhow::Error::msg)
    }

    fn poll(&mut self, budget: Duration) -> Option<EngineResponse> {
        let deadline = Instant::now() + budget;
        while self.pending {
            let reply = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .ok()?;
            if let Some(response) = self.engine.cpu_apply(self.sid, reply, now()) {
                self.pending = false;
                return Some(response);
            }
        }
        None
    }

    fn input(&mut self, code: i32) -> Result<EngineResponse> {
        if u8::try_from(code).is_ok_and(|ch| self.engine.cpu_implicit_key(ch)) {
            self.poll(Duration::from_millis(500));
        }
        let number = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        self.pending = false;
        let response = if code >= 1000 {
            self.engine
                .select_candidate_global(self.sid, usize::try_from(code - 1000)?, now())
        } else if (300..=308).contains(&code) {
            self.engine
                .select_previous_page(self.sid, usize::try_from(code - 300)?, now())
                .context("expired candidate page")?
        } else if (256..=264).contains(&code) {
            self.engine
                .select_candidate(self.sid, usize::try_from(code - 256)?, now())
        } else {
            let ascii_char = if matches!(code, 270 | 271) {
                0
            } else {
                u8::try_from(code)?
            };
            let key_code = match code {
                270 => 116,
                271 => 121,
                8 => 51,
                13 => 36,
                32 => 49,
                27 => 53,
                _ => 0,
            };
            self.engine.process_key(
                self.sid,
                KeyEvent {
                    ascii_char,
                    key_code,
                    shift: false,
                    has_command_or_ctrl: false,
                    secure_input: false,
                },
                now(),
            )
        };
        if !response.preedit_text.is_empty()
            && let Some(request) = self.engine.cpu_request(self.sid, now())
        {
            let due =
                Instant::now() + Duration::from_millis(if request.incomplete() { 150 } else { 0 });
            self.pending = self
                .jobs
                .send(Job {
                    number,
                    due,
                    request,
                })
                .is_ok();
        }
        Ok(response)
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.seq.fetch_add(1, Ordering::AcqRel);
        self.engine.destroy_session(self.sid);
    }
}

thread_local! {
    #[allow(clippy::missing_const_for_thread_local)] // Android emulated TLS expands to a lazy initializer.
    static SESSION: RefCell<Option<Keyboard>> = const { RefCell::new(None) };
}

// One flat UTF-8 frame per visible update. Lengths count bytes, not UTF-16 units.
fn frame(mut out: &mut [u8], response: &EngineResponse, pending: bool) -> Result<i32> {
    use std::io::Write;
    let capacity = out.len();
    out.write_all(&[u8::from(pending), u8::from(response.handled)])?;
    for s in [
        response.committed_text.as_str(),
        response.preedit_text.as_str(),
    ]
    .into_iter()
    .chain(response.candidates.iter().map(|c| c.text.as_str()))
    {
        out.write_all(&u32::try_from(s.len())?.to_le_bytes())?;
        out.write_all(s.as_bytes())?;
    }
    Ok(i32::try_from(capacity - out.len())?)
}

fn dispatch(code: i32, buffer: &mut [u8]) -> Result<i32> {
    SESSION.with_borrow_mut(|slot| {
        match code {
            -2 => {
                slot.take();
                return Ok(0);
            }
            -1 => {
                let mut fields = buffer.split(|&b| b == 0);
                let root = Path::new(std::str::from_utf8(fields.next().context("path")?)?);
                let app = std::str::from_utf8(fields.next().context("app")?)?;
                let scheme = match fields.next().context("scheme")? {
                    b"" => None,
                    b"MICROSOFT" => Some(ShuangpinScheme::Microsoft),
                    b"FULL" => Some(ShuangpinScheme::Full),
                    b"XIAOHE" => Some(ShuangpinScheme::Xiaohe),
                    b"ZIRANMA" => Some(ShuangpinScheme::Ziranma),
                    _ => anyhow::bail!("unknown pinyin scheme"),
                };
                *slot = Some(Keyboard::open(root, app, scheme)?);
                return Ok(0);
            }
            _ => {}
        }
        let session = slot.as_mut().context("closed")?;
        if code == -3 {
            let mut fields = buffer.split(|&b| b == 0);
            let left = std::str::from_utf8(fields.next().context("left context")?)?;
            let right = std::str::from_utf8(fields.next().context("right context")?)?;
            session
                .engine
                .sync_surrounding_context_with_right(session.sid, left, right);
            return Ok(0);
        }
        // Negative codes below the context command read a slice without changing
        // selection or submitting new work. The first frame flag means more rows.
        if code <= -4 {
            let offset = usize::try_from(-4 - code)?;
            let slice = session.engine.candidates_slice(session.sid, offset, 40);
            let more = offset + slice.candidates.len() < slice.total_candidates;
            return frame(
                buffer,
                &EngineResponse {
                    candidates: slice.candidates,
                    handled: true,
                    ..EngineResponse::default()
                },
                more,
            );
        }
        let response = if code == 0 {
            let Some(response) = session.poll(Duration::ZERO) else {
                return Ok(0);
            };
            response
        } else {
            session.input(code)?
        };
        frame(buffer, &response, session.pending)
    })
}

/// Execute an event on the owning Java thread.
///
/// # Safety
/// The JNI shim must supply an exclusive writable buffer of `len` bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chime_android_event(code: i32, buffer: *mut u8, len: usize) -> i32 {
    if buffer.is_null() || len > isize::MAX as usize {
        return -1;
    }
    // SAFETY: JNI holds the direct buffer live and exclusively for this call.
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer, len) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(code, bytes)))
        .ok()
        .and_then(Result::ok)
        .unwrap_or(-1)
}

/// Runs an Android settings operation and sends its UTF-8 result through the JNI shim.
///
/// # Safety
/// Both pointers must reference readable buffers of the indicated lengths for this call.
/// The callback must consume the result before returning and must not unwind across the ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chime_android_settings(
    root: *const u8,
    root_len: usize,
    operation: i32,
    payload: *const u8,
    payload_len: usize,
    context: *mut c_void,
    result: extern "C" fn(*mut c_void, *const u8, usize),
) {
    if root.is_null()
        || root_len == 0
        || root_len > isize::MAX as usize
        || payload.is_null()
        || payload_len > isize::MAX as usize
    {
        return;
    }
    // SAFETY: JNI holds both input buffers live throughout this call.
    let root = unsafe { std::slice::from_raw_parts(root, root_len) };
    let payload = unsafe { std::slice::from_raw_parts(payload, payload_len) };
    if let Ok(Ok(json)) = std::panic::catch_unwind(|| {
        let root = Path::new(std::str::from_utf8(root)?);
        settings::request(root, operation, payload)
    }) {
        result(context, json.as_ptr(), json.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_counts_utf8_bytes_and_rejects_short_buffers() -> Result<()> {
        let response = EngineResponse {
            handled: true,
            committed_text: "中".into(),
            preedit_text: "ni".into(),
            ..EngineResponse::default()
        };
        let mut bytes = [0; 15];
        assert_eq!(frame(&mut bytes, &response, true)?, 15);
        assert_eq!(&bytes[..6], &[1, 1, 3, 0, 0, 0]);
        assert_eq!(&bytes[6..9], "中".as_bytes());
        assert_eq!(&bytes[9..], &[2, 0, 0, 0, b'n', b'i']);
        assert!(frame(&mut bytes[..14], &response, true).is_err());
        Ok(())
    }

    #[test]
    fn live_reload_applies_profile_to_existing_engine() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut engine = ChimeEngine::with_data_dir(&settings::profile(root), None)?;
        let sid = engine.create_session("test");
        let (jobs, _job_receiver) = mpsc::channel();
        let (_reply_sender, replies) = mpsc::channel();
        let seq = Arc::new(AtomicU64::new(0));
        SESSION.with_borrow_mut(|slot| {
            *slot = Some(Keyboard {
                root: root.to_path_buf(),
                engine,
                sid,
                seq: seq.clone(),
                jobs,
                replies,
                pending: true,
            });
        });
        settings::request(root, 1, br#"{"scheme":"microsoft"}"#)?;
        settings::request(
            root,
            3,
            br#"{"version":1,"exported_at_secs":1,"habits":[{"reading":"ceshi","surface":"test","weight":1,"last_used_secs":1,"commit_count":2}]}"#,
        )?;
        assert_eq!(settings::request(root, 4, b"")?, b"{}");
        let session = SESSION
            .with_borrow_mut(Option::take)
            .context("active session")?;
        assert_eq!(session.sid, sid);
        assert_eq!(session.engine.config().scheme, ShuangpinScheme::Microsoft);
        assert_eq!(session.engine.status().learned_habits, 1);
        assert_eq!(seq.load(Ordering::Acquire), 1);
        assert!(!session.pending);
        Ok(())
    }
}
