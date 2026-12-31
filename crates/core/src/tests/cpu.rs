use super::{ChimeEngine, CpuReply, key};

#[test]
fn cpu_reply_requires_current_untouched_generation() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = ChimeEngine::default();
    let now = 1_720_000_000;
    let sid = engine.create_session("test.editor");
    let other = engine.create_session("test.other");
    engine.sync_surrounding_context_with_right(sid, "上文", "下文");
    for b in b"nihao" {
        engine.process_key(sid, key(*b, 0), now);
    }
    let req = serde_json::to_value(engine.cpu_request(sid, now).ok_or("missing CPU request")?)?;
    assert_eq!(req["keys"], "nihao");
    assert_eq!(req["context"], "上文");
    assert_eq!(req["scoring_mode"], "OpenContextual");
    let mut reply = serde_json::json!({
        "session_id":sid,"generation_id":req["generation_id"],"keys":"nihao",
        "elapsed_ms":1,"candidates":[{"text":"拟好","score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":5}]
    });
    let parse = |v: &serde_json::Value| serde_json::from_value::<CpuReply>(v.clone());
    assert!(engine.cpu_apply(other, parse(&reply)?, now).is_none());
    let mut wrong = reply.clone();
    wrong["keys"] = "nikao".into();
    assert!(engine.cpu_apply(sid, parse(&wrong)?, now).is_none());
    let updated = engine
        .cpu_apply(sid, parse(&reply)?, now)
        .ok_or("no CPU refresh")?;
    assert_eq!(updated.candidates[0].text, "拟好");
    assert!(engine.cpu_apply(sid, parse(&reply)?, now).is_none());
    let committed = engine.process_key(sid, key(b' ', 49), now);
    assert_eq!(committed.committed_text, updated.candidates[0].text);
    for b in b"nihao" {
        engine.process_key(sid, key(*b, 0), now);
    }
    let fresh = serde_json::to_value(
        engine
            .cpu_request(sid, now)
            .ok_or("missing second request")?,
    )?;
    assert_ne!(fresh["generation_id"], req["generation_id"]);
    assert!(engine.cpu_apply(sid, parse(&reply)?, now).is_none());
    reply["generation_id"] = fresh["generation_id"].clone();
    engine.toggle_grid_expanded(sid);
    assert!(engine.cpu_apply(sid, parse(&reply)?, now).is_none());
    engine.destroy_session(sid);
    assert!(engine.cpu_apply(sid, parse(&reply)?, now).is_none());
    Ok(())
}

#[test]
fn cpu_click_uses_visible_page_once() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = ChimeEngine::default();
    let sid = engine.create_session("test.editor");
    let now = 1_720_000_000;
    let mut visible = String::new();
    for b in b"nihao" {
        visible = engine.process_key(sid, key(*b, 0), now).candidates[0]
            .text
            .clone();
    }
    let req = serde_json::to_value(engine.cpu_request(sid, now).ok_or("no request")?)?;
    let reply = serde_json::from_value(serde_json::json!({
        "session_id":sid,"generation_id":req["generation_id"],"keys":"nihao",
        "elapsed_ms":1,"candidates":[{"text":"拟好","score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":5}]
    }))?;
    assert_ne!(
        visible,
        engine
            .cpu_apply(sid, reply, now)
            .ok_or("no refresh")?
            .candidates[0]
            .text
    );
    assert_eq!(
        engine
            .select_previous_page(sid, 0, now)
            .ok_or("lost click")?
            .committed_text,
        visible
    );
    assert!(engine.select_previous_page(sid, 0, now).is_none());
    assert!(engine.cpu_implicit_key(b','));
    assert!(!engine.cpu_implicit_key(b'1'));
    Ok(())
}

#[test]
fn cpu_stable_top_prefix_survives_append_until_next_refresh()
-> Result<(), Box<dyn std::error::Error>> {
    let mut engine = ChimeEngine::default();
    let sid = engine.create_session("test.editor");
    let now = 1_720_000_000;
    for b in b"nihao" {
        engine.process_key(sid, key(*b, 0), now);
    }
    let req = serde_json::to_value(engine.cpu_request(sid, now).ok_or("missing CPU request")?)?;
    let parse = |v: &serde_json::Value| serde_json::from_value::<CpuReply>(v.clone());
    let reply = serde_json::json!({
        "session_id":sid,"generation_id":req["generation_id"],"keys":"nihao",
        "elapsed_ms":1,"candidates":[{"text":"拟好","score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":5}]
    });
    let refreshed = engine
        .cpu_apply(sid, parse(&reply)?, now)
        .ok_or("no CPU refresh")?;
    assert_eq!(refreshed.candidates[0].text, "拟好");

    let mut latest = refreshed;
    for b in b"ma" {
        latest = engine.process_key(sid, key(*b, 0), now);
    }
    assert_eq!(latest.candidates[0].consumed_bytes, 7);
    assert!(latest.candidates[0].text.starts_with("拟好"));

    // The provisional top must not leak into the next Route A request as Stage-1 evidence.
    let next_req = engine
        .cpu_request(sid, now)
        .ok_or("missing next CPU request")?;
    let next_val = serde_json::to_value(&next_req)?;
    assert_eq!(next_val["keys"], "nihaoma");
    assert!(
        !next_val.to_string().contains("拟好"),
        "stable placeholder leaked into CPU request"
    );
    let next_gen = next_val["generation_id"].clone();
    let next_reply = serde_json::json!({
        "session_id":sid,"generation_id":next_gen,"keys":"nihaoma",
        "elapsed_ms":1,"candidates":[{"text":"拟好吗","score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":7}]
    });
    let refreshed = engine
        .cpu_apply(sid, parse(&next_reply)?, now)
        .ok_or("no second CPU refresh")?;
    assert_eq!(refreshed.candidates[0].text, "拟好吗");

    let after_append = engine.process_key(sid, key(b'b', 0), now);
    assert!(after_append.candidates[0].text.starts_with("拟好吗"));
    let _ = engine.process_key(sid, key(0, 0x33), now);
    let session = engine
        .sessions
        .iter()
        .find(|session| session.id.raw() == sid)
        .ok_or("missing session")?;
    assert!(session.composing.stable_prefix.is_none());
    assert!(session.composing.stable_placeholder.is_none());
    Ok(())
}

fn shuangpin_prefix(
    scheme: chime_phonetics::ShuangpinScheme,
    raw: &str,
    text: &str,
) -> Result<(ChimeEngine, u64, u64), Box<dyn std::error::Error>> {
    let mut engine = ChimeEngine::default();
    let mut cfg = engine.config().clone();
    cfg.scheme = scheme;
    engine.update_config(cfg)?;
    let sid = engine.create_session("test.editor");
    let now = 1_720_000_000;
    for b in raw.bytes() {
        engine.process_key(sid, key(b, 0), now);
    }
    let req = serde_json::to_value(engine.cpu_request(sid, now).ok_or("missing CPU request")?)?;
    let reply = serde_json::json!({
        "session_id":sid,"generation_id":req["generation_id"],"keys":raw,
        "elapsed_ms":1,"candidates":[{"text":text,"score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":raw.len()}]
    });
    engine
        .cpu_apply(sid, serde_json::from_value(reply)?, now)
        .ok_or("missing CPU refresh")?;
    Ok((engine, sid, now))
}

#[test]
fn cpu_shuangpin_microsoft_backs_off_last_complete_syllable()
-> Result<(), Box<dyn std::error::Error>> {
    let (engine, _, _) = shuangpin_prefix(
        chime_phonetics::ShuangpinScheme::Microsoft,
        "womfiif",
        "我们吃分",
    )?;
    let session = &engine.sessions[0];
    let stable = session
        .composing
        .stable_prefix
        .as_ref()
        .ok_or("missing stable prefix")?;
    assert_eq!(stable.raw, "womf");
    assert_eq!(stable.candidate.text, "我们");
    assert_eq!(stable.candidate.consumed_bytes, 4);
    Ok(())
}

#[test]
fn cpu_shuangpin_completed_pair_replaces_the_initial_guess()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut engine, sid, now) =
        shuangpin_prefix(chime_phonetics::ShuangpinScheme::Xiaohe, "uiys", "使用")?;
    engine.process_key(sid, key(b'x', 0), now);

    // A neural reply for the incomplete syllable must not leave a mid-syllable stable prefix
    // behind that would append an extra character when the final key arrives.
    let mid_req = serde_json::to_value(engine.cpu_request(sid, now).ok_or("missing mid request")?)?;
    let mid_reply = serde_json::json!({
        "session_id":sid,"generation_id":mid_req["generation_id"],"keys":"uiysx",
        "elapsed_ms":1,"candidates":[{"text":"使用想","score":-1.0,"lm":-1.0,"channel":0.0,"is_exact":true,"consumed_bytes":5}]
    });
    assert!(
        engine
            .cpu_apply(sid, serde_json::from_value(mid_reply)?, now)
            .is_some()
    );
    let session = engine
        .sessions
        .iter()
        .find(|session| session.id.raw() == sid)
        .ok_or("missing session")?;
    assert!(
        session.composing.stable_prefix.is_none(),
        "mid-syllable neural reply must not keep a stable prefix"
    );
    let completed = engine.process_key(sid, key(b'm', 0), now);
    assert!(
        !completed.candidates[0].text.contains('想'),
        "completed Shuangpin syllable carried an abbreviation forward: {:?}",
        completed.candidates[0].text
    );
    Ok(())
}

#[test]
fn cpu_shuangpin_trailing_initial_predicts_a_word_after_a_stable_prefix()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut engine, sid, now) =
        shuangpin_prefix(chime_phonetics::ShuangpinScheme::Microsoft, "womf", "我们")?;
    engine
        .lexicon_mut()
        .insert_pinyin_word("吃饭", "chi fan", -2.8, false);
    for b in b"ii" {
        engine.process_key(sid, key(*b, 0), now);
    }
    for (b, len) in [(b'f', 7), (b'j', 8)] {
        let page = engine.process_key(sid, key(b, 0), now);
        assert_eq!(page.candidates[0].text, "我们吃饭");
        assert_eq!(page.candidates[0].consumed_bytes, len);
        assert_eq!(
            page.candidates
                .iter()
                .filter(|c| c.text == "我们吃饭")
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn cpu_shuangpin_complete_pair_plus_partial_key_keeps_complete_part()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut engine, sid, now) =
        shuangpin_prefix(chime_phonetics::ShuangpinScheme::Microsoft, "womf", "我们")?;
    let _ = engine.process_key(sid, key(b'i', 0), now);
    let complete_pair = engine.process_key(sid, key(b'i', 0), now);
    assert_eq!(complete_pair.candidates[0].text, "我们吃");
    // The final initial may be expanded, but must not split the preceding pair
    // or be forced into a literal ASCII suffix.
    let partial = engine.process_key(sid, key(b'f', 0), now);
    assert_eq!(partial.candidates[0].text, "我们吃");
    assert_eq!(partial.candidates[0].consumed_bytes, 6);
    let selected = engine.process_key(sid, key(b' ', 49), now);
    assert!(selected.committed_text.is_empty());
    let comp = &engine.sessions[0].composing;
    assert_eq!(comp.partial_prefix, "我们吃");
    assert_eq!(comp.keys.as_str(), "f");
    Ok(())
}
