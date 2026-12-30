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
