"""Replay keyboard events against an isolated Stage 1 C ABI build on Linux."""

import argparse
import ctypes as c
import gzip
import hashlib
import json
import math
from pathlib import Path
import resource
import tempfile
import time


def bind(path):
    lib = c.CDLL(str(path.resolve()))
    ptr, s, u = c.c_void_p, c.c_char_p, c.c_uint64

    def fn(name, result, *args):
        f = getattr(lib, "chime_" + name)
        f.argtypes = args
        f.restype = result

    fn("engine_new_with_dirs", ptr, s, s)
    fn("engine_free", None, ptr)
    fn("session_create", u, ptr, s)
    fn("session_destroy", None, ptr, u)
    fn("sync_context_ex", None, ptr, u, s, s)
    fn("process_key", ptr, ptr, u, c.c_uint8, c.c_uint16, c.c_bool, c.c_bool, c.c_bool)
    fn("string_free", None, ptr)
    return lib


def rows(path):
    if path.name.endswith(".jsonl.gz"):
        with gzip.open(path, "rt", encoding="utf-8") as data:
            for line in data:
                item = json.loads(line)
                if (
                    item["level"] == "clause"
                    and item["style"] == "full"
                    and item["context"]
                ):
                    context = " ".join(item["context"][-64:].split())
                    yield item["id"], "full", "linux.replay", context, item[
                        "input"
                    ], item["gold"]
        return
    for line in path.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        if fields[:4] == ["id", "split", "keys", "gold"]:
            continue
        if len(fields) == 7 and fields[6] == "fuzzy=classic":
            continue
        if len(fields) == 6:
            yield fields
        elif len(fields) == 2 or len(fields) >= 15:
            keys, gold = fields if len(fields) == 2 else fields[2:4]
            yield path.stem, "full", "linux.replay", "", keys, gold
        else:
            raise ValueError(line)


def percentiles(values):
    ordered = sorted(values)
    return [
        round(ordered[math.ceil(len(values) * p / 100) - 1], 3) for p in (50, 95, 99)
    ]


def run(args):
    lib = bind(args.library)
    dictionary = args.resources / "core.imedict"
    with dictionary.open("rb") as stream:
        header = stream.read(8)
    if header != b"CHIMED02":
        raise ValueError(dictionary)
    cases = [row for row in rows(args.suite) if row[1] == args.scheme][: args.limit]
    if not cases:
        raise ValueError("No cases for this scheme")
    with tempfile.TemporaryDirectory() as support:
        (Path(support) / "config.toml").write_text(f'scheme = "{args.scheme}"\n')
        start = time.perf_counter()
        engine = lib.chime_engine_new_with_dirs(
            support.encode(), bytes(args.resources.resolve())
        )
        if not engine:
            raise RuntimeError("Failed to load engine")
        loaded = time.perf_counter()
        cpu = time.process_time()
        latencies, spaces = [], []
        correct = top = 0
        try:
            for _, _, app, left, keys, gold in cases:
                sid = lib.chime_session_create(engine, app.encode())
                if not sid:
                    raise RuntimeError("Session creation failed")
                lib.chime_sync_context_ex(
                    engine, sid, b"" if args.no_context else left.encode(), b""
                )
                committed = ""
                deadline = time.perf_counter()
                for i, key in enumerate(keys.encode("ascii") + b" "):
                    space = i == len(keys)
                    if i:
                        deadline += (args.gap if space else args.interval) / 1000
                    delay = deadline - time.perf_counter()
                    if delay > 0:
                        time.sleep(delay)
                    before = time.perf_counter()
                    data = lib.chime_process_key(
                        engine, sid, key, 49 if key == 32 else 0, False, False, False
                    )
                    if not data:
                        raise RuntimeError("Null key response")
                    try:
                        response = json.loads(c.string_at(data))
                    finally:
                        lib.chime_string_free(data)
                    (spaces if space else latencies).append(
                        (time.perf_counter() - before) * 1000
                    )
                    committed += response["committed_text"]
                    if not response["handled"]:
                        committed += chr(key)
                    if i == len(keys) - 1:
                        candidates = response["candidates"]
                        top += (
                            committed + (candidates[0]["text"] if candidates else "")
                            == gold
                        )
                correct += committed == gold
                lib.chime_session_destroy(engine, sid)
        finally:
            lib.chime_engine_free(engine)
        elapsed = time.perf_counter() - loaded
        cpu_used = time.process_time() - cpu
        print(
            json.dumps(
                dict(
                    suite=str(args.suite),
                    sha256=hashlib.sha256(args.suite.read_bytes()).hexdigest(),
                    scheme=args.scheme,
                    no_context=args.no_context,
                    n=len(cases),
                    interval_ms=args.interval,
                    gap_ms=args.gap,
                    load_ms=round((loaded - start) * 1000, 2),
                    keys=len(latencies),
                    key_ms=percentiles(latencies),
                    space_ms=percentiles(spaces),
                    top1=top,
                    committed=correct,
                    cpu_percent=round(100 * cpu_used / elapsed, 2),
                    peak_rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
                )
            )
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("library", "resources", "suite"):
        parser.add_argument(name, type=Path)
    parser.add_argument(
        "--scheme", choices=["full", "microsoft", "xiaohe", "ziranma"], default="full"
    )
    parser.add_argument("--interval", type=int, default=0)
    parser.add_argument("--gap", type=int, default=0)
    parser.add_argument("--no-context", action="store_true")
    parser.add_argument("--limit", type=int)
    run(parser.parse_args())
