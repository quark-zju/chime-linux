use super::*;

fn request(id: u64, session_id: u64) -> Envelope {
    Envelope {
        id,
        request: Command::Decode(Box::new(Request {
            session_id,
            generation_id: id,
            decode: RouteADecodeRequest {
                app_bundle_id: String::new(),
                left_context: String::new(),
                raw_input: "n".into(),
                beam_width: 6,
                scheme: chime_phonetics::ShuangpinScheme::Microsoft,
                fuzzy: chime_phonetics::FuzzyConfig::default(),
                pangu_spacing: true,
                scoring_mode: chime_neural::ScoringMode::ClosedSentence,
                extra_stage1_candidates: vec![],
                session_entities: vec![],
                dynamic_entities: vec![],
            },
            beam: BeamSearchConfig::default(),
            channel: ChannelConfig::default(),
            incomplete: true,
        })),
    }
}

#[test]
fn only_current_space_can_expedite() -> Result<()> {
    let inbox = Inbox::default();
    inbox.submit(request(7, 1));
    let old = BeamCancelToken::new(&inbox.seq, 1);
    inbox.submit(request(8, 1));
    assert!(old.is_cancelled());
    inbox.read(&b"invalid\n{\"id\":7,\"request\":\"expedite\"}\n"[..])?;
    let due = || {
        let slot = inbox.slot.lock().ok()?;
        let job = slot.pending.as_ref()?;
        Some((job.id, job.due.duration_since(job.start)))
    };
    assert_eq!(due(), Some((8, Duration::from_millis(150))));
    inbox.read(&b"{\"id\":8,\"request\":\"expedite\"}\n"[..])?;
    assert_eq!(due(), Some((8, Duration::ZERO)));
    assert_eq!(inbox.seq.load(Ordering::Acquire), 2);
    Ok(())
}

#[test]
fn cache_boundary_survives_coalescing() -> Result<()> {
    let inbox = Inbox::default();
    let state = || {
        inbox
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    inbox.submit(request(1, 1));
    state().clear = false;
    inbox.submit(request(2, 1));
    assert!(!state().clear);
    inbox.submit(request(3, 2));
    inbox.submit(request(4, 1));
    assert!(state().clear);
    state().clear = false;
    let old = BeamCancelToken::new(&inbox.seq, 4);
    inbox.read(&b"{\"id\":5,\"request\":null}\n"[..])?;
    assert!(old.is_cancelled());
    assert!(state().pending.is_none());
    inbox.submit(request(6, 1));
    assert!(state().clear);
    inbox.close();
    assert!(state().closed);
    assert!(state().pending.is_none());
    Ok(())
}
