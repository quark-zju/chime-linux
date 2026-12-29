"""Check the v0.46.0 Rust backend without a second inference runtime."""

import argparse
import json
import math
from pathlib import Path
import subprocess

# Dense FP32 reference collected before removing the legacy Linux worker.
CASES = [
    (
        "nihao",
        "",
        ["你好", "呢好", "拟好", "倪浩", "拟号", "昵号"],
        [-8.06590, -18.08359, -19.32896, -19.64491, -20.33000, -20.82067],
    ),
    (
        "tianqi",
        "今天",
        ["天气", "天启", "天漆", "天起", "天奇", "天崎"],
        [-3.81114, -14.00170, -15.21941, -15.73402, -16.17798, -16.70730],
    ),
    (
        "zaiVSCode",
        "",
        ["在 VSCode", "在 vscode", "在 vsCode", "再 VSCode", "载 VSCode", "在 vsco 的"],
        [-27.99887, -30.81625, -33.16307, -34.88371, -35.04972, -37.20155],
    ),
]


def compare(name, actual, expected, tolerance):
    if not all(map(math.isfinite, actual)):
        raise ValueError(f"{name}: non-finite score")
    error = max(abs(x - y) for x, y in zip(actual, expected, strict=True))
    if error > tolerance:
        raise ValueError(f"{name}: max error {error} exceeds {tolerance}")
    print(name, "max error", error, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("examples", type=Path)
    parser.add_argument("model", type=Path)
    parser.add_argument(
        "--mode", choices=["fp32", "residual", "int8"], default="residual"
    )
    parser.add_argument("--repeats", type=int, default=1)
    args = parser.parse_args()
    tolerance = {"fp32": 0.0001, "residual": 0.01, "int8": 1.0}[args.mode]
    # The probe also checks incremental KV against full evaluation, batch tails,
    # cache eviction, duplicate parents, cancellation and branch isolation.
    case = dict(
        prefix=[1, 87, 345, 1012],
        gather=[2, 41, 740],
        children=[87, 740],
        next=[345, 1012],
    )
    trace = json.loads(
        subprocess.check_output(
            [args.examples / "probe", args.model], input=json.dumps(case).encode()
        )
    )
    for snapshot, scores in zip(
        [trace["prefix"], *[pair[1] for pair in trace["branches"]]],
        [
            [-4.603290, -12.365916, -7.094377],
            [-4.023554, -11.952093, -6.518072],
            [-5.223560, -12.864943, -2.570077],
        ],
        strict=True,
    ):
        compare("sparse", snapshot["sparse"], scores, tolerance)
    for _ in range(args.repeats):
        for keys, context, texts, scores in CASES:
            rows = json.loads(
                subprocess.check_output(
                    [args.examples / "route", args.model, keys, context]
                )
            )
            if args.mode == "int8":
                if not rows or rows[0]["text"] != texts[0]:
                    raise ValueError(f"{keys}: first candidate changed")
                compare(keys, [rows[0]["score"]], scores[:1], tolerance)
            else:
                if [r["text"] for r in rows] != texts:
                    raise ValueError(f"{keys}: candidate order changed")
                compare(keys, [r["score"] for r in rows], scores, tolerance)


if __name__ == "__main__":
    main()
