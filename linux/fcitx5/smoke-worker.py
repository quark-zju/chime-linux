#!/usr/bin/env python3
"""Send fixture results even after the frontend cancels the request."""

import json
import os
from pathlib import Path
import sys

wait_mode = os.environ.get("CHIME_TEST_CPU_WAIT")
if wait_mode == "reconnect":
    marker = Path(os.environ["XDG_RUNTIME_DIR"]) / "first-run"
    if not marker.exists():
        marker.touch()
        wait_mode = "disconnect"
pending = None
for line in sys.stdin:
    envelope = json.loads(line)
    request = envelope["request"]
    if request is None or wait_mode in {"timeout", "next-key"}:
        continue
    if wait_mode == "disconnect":
        if request == "expedite":
            break
        continue
    if request == "expedite":
        if not pending or pending["id"] != envelope["id"]:
            continue
        request = pending["request"]
    elif wait_mode in {"reply", "punctuation"}:
        pending = envelope
        continue
    keys = request["keys"]
    candidate = {
        "text": {
            "nihao": "拟好",
            "wowanshangyoudianshi": "我晚上有点事",
        }.get(keys, "过期"),
        "score": -1.0,
        "lm": -1.0,
        "channel": 0.0,
        "is_exact": True,
        "consumed_bytes": len(keys),
    }
    print(
        json.dumps(
            {
                "id": envelope["id"],
                "result": {
                    "session_id": request["session_id"],
                    "generation_id": request["generation_id"],
                    "keys": keys,
                    "elapsed_ms": 1,
                    "candidates": [candidate],
                },
            }
        ),
        flush=True,
    )
