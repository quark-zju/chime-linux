"""Time Core + latest-only CPU inference and send actual space events via the C ABI."""

import argparse
import ctypes as c
import json
import os
import select
import subprocess
import tempfile
from pathlib import Path
from time import monotonic, sleep

from replay import bind, percentiles, rows


class Service:
    """Run the installed helper over the same line protocol as Fcitx."""

    def __init__(self, client, directory):
        self.proc = subprocess.Popen(
            [client.resolve()],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=dict(os.environ, CHIME_CPU_MODEL=str(directory.resolve())),
        )
        self.buffer = bytearray()
        self.seq = 0

    def send(self, seq, request):
        data = json.dumps({"id": seq, "request": request}).encode() + b"\n"
        self.proc.stdin.write(data)
        self.proc.stdin.flush()

    def submit(self, payload):
        self.seq += 1
        self.send(self.seq, payload)
        return self.seq

    def expedite(self, seq):
        self.send(seq, "expedite")

    def poll(self, seq, timeout):
        deadline = monotonic() + timeout
        while True:
            while b"\n" not in self.buffer:
                if not select.select(
                    [self.proc.stdout], [], [], max(0, deadline - monotonic())
                )[0]:
                    return None
                data = os.read(self.proc.stdout.fileno(), 65536)
                if not data:
                    raise RuntimeError("helper disconnected")
                self.buffer.extend(data)
            line, _, self.buffer = self.buffer.partition(b"\n")
            reply = json.loads(line)
            if reply["id"] == seq:
                return reply["result"]

    def close(self):
        try:
            self.proc.stdin.close()
            if self.proc.wait(timeout=5):
                raise RuntimeError("helper failed")
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait()
            self.proc.stdout.close()


def take(lib, data):
    if not data:
        return None
    try:
        return json.loads(c.string_at(data))
    finally:
        lib.chime_string_free(data)


def apply_result(lib, engine, sid, result):
    return take(lib, lib.chime_cpu_apply(engine, sid, json.dumps(result).encode()))


def play(lib, engine, worker, row, interval, gap, commit_wait_ms=500):
    _, _, app, context, keys, gold = row
    sid = lib.chime_session_create(engine, app.encode())
    if not sid:
        raise RuntimeError("session creation failed")
    try:
        lib.chime_sync_context_ex(engine, sid, context.encode(), b"")
        times = []
        committed = ""
        ready_at = None
        applied = 0
        deadline = monotonic()
        for i, key in enumerate(keys.encode("ascii")):
            before = monotonic()
            snapshot = take(
                lib, lib.chime_process_key(engine, sid, key, 0, False, False, False)
            )
            if snapshot is None:
                raise RuntimeError("missing Stage 1 response")
            committed += snapshot["committed_text"]
            if not snapshot["handled"]:
                committed += chr(key)
            request = take(lib, lib.chime_cpu_request(engine, sid))
            final = i + 1 == len(keys)
            deadline += (gap if final else interval) / 1000
            if request:
                gen = worker.submit(request)
            times.append((monotonic() - before) * 1000)
            if final:
                stage1 = first(snapshot)
            if request:
                wait = 60 if final and gap < 0 else max(0, deadline - monotonic())
                result = worker.poll(gen, wait)
                if result is not None:
                    updated = apply_result(lib, engine, sid, result)
                    if updated:
                        applied += 1
                        snapshot = updated
                        if final:
                            ready_at = (monotonic() - before) * 1000
                elif final and gap < 0:
                    raise TimeoutError("worker did not complete")
            if deadline > monotonic():
                sleep(max(0, deadline - monotonic()))
        displayed = first(snapshot)
        ready_before_space = ready_at is not None
        space = monotonic()
        if gap >= 0 and commit_wait_ms and request and result is None:
            worker.expedite(gen)
            wait = max(0, space + commit_wait_ms / 1000 - monotonic())
            result = worker.poll(gen, wait)
            if result is not None:
                updated = apply_result(lib, engine, sid, result)
                if updated:
                    applied += 1
                    snapshot = updated
                    ready_at = (monotonic() - before) * 1000
        out = take(lib, lib.chime_process_key(engine, sid, 32, 49, False, False, False))
        elapsed = (monotonic() - space) * 1000
        if out is None:
            raise RuntimeError("missing commit response")
        committed += out["committed_text"]
        if not out["handled"]:
            committed += " "
        record = dict(
            keys=keys,
            interval_ms=interval,
            gap_ms=gap,
            commit_wait_ms=commit_wait_ms,
            stage1=stage1,
            displayed=displayed,
            ready_before_space=ready_before_space,
            committed=committed,
            correct=committed == gold,
            refreshes=applied,
            final_refresh_ms=ready_at,
            actual_gap_ms=(space - before) * 1000,
            space_ms=elapsed,
            key_ms=percentiles(times),
        )
    finally:
        worker.submit(None)
        lib.chime_session_destroy(engine, sid)
    return record


def first(snapshot):
    return snapshot["candidates"][0]["text"] if snapshot["candidates"] else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("library", "resources", "client", "suite"):
        parser.add_argument(name, type=Path)
    parser.add_argument(
        "--scheme", choices=("full", "microsoft", "xiaohe", "ziranma"), default="full"
    )
    parser.add_argument("--limit", type=int, default=3)
    parser.add_argument("--interval", type=int, default=80)
    parser.add_argument(
        "--commit-wait-ms",
        type=int,
        default=500,
        help="maximum Space-time wait for the pending final result (default: 500)",
    )
    parser.add_argument(
        "--gaps",
        type=int,
        nargs="+",
        default=[0, 100, 200, -1],
        help="milliseconds after last key, or -1 to await completion",
    )
    args = parser.parse_args()
    if (
        args.interval < 0
        or args.commit_wait_ms < 0
        or min(args.gaps) < -1
        or args.limit < 1
    ):
        parser.error("invalid timing or limit")
    cases = [r for r in rows(args.suite) if r[1] == args.scheme][: args.limit]
    if not cases or not (args.resources / "core.imedict").is_file():
        parser.error("missing cases or core.imedict")
    lib = bind(args.library)
    lib.chime_cpu_request.argtypes = [c.c_void_p, c.c_uint64]
    lib.chime_cpu_request.restype = c.c_void_p
    lib.chime_cpu_apply.argtypes = [c.c_void_p, c.c_uint64, c.c_char_p]
    lib.chime_cpu_apply.restype = c.c_void_p
    directory = args.resources / "neural"
    worker = Service(args.client, directory)
    try:
        for gap in args.gaps:
            for case in cases:
                # Keep learning from one trial out of every subsequent trial.
                with tempfile.TemporaryDirectory() as support:
                    (Path(support) / "config.toml").write_text(
                        f'scheme = "{args.scheme}"\n'
                    )
                    engine = lib.chime_engine_new_with_dirs(
                        support.encode(), bytes(args.resources.resolve())
                    )
                    if not engine:
                        raise RuntimeError("engine creation failed")
                    try:
                        print(
                            json.dumps(
                                play(
                                    lib,
                                    engine,
                                    worker,
                                    case,
                                    args.interval,
                                    gap,
                                    args.commit_wait_ms,
                                ),
                                ensure_ascii=False,
                            ),
                            flush=True,
                        )
                    finally:
                        lib.chime_engine_free(engine)
    finally:
        worker.close()


if __name__ == "__main__":
    main()
