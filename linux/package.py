#!/usr/bin/env python3
"""Build and stage the Chime Fcitx5 keyboard from a local source tree."""

import argparse
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "linux/assets.sha256"
RESOURCES = [line.split(maxsplit=1)[1] for line in MANIFEST.read_text().splitlines()]


def verify(assets):
    subprocess.run(["sha256sum", "--strict", "-c", MANIFEST], cwd=assets, check=True)


def stage(build, assets, destination):
    files = [
        (build / "rust/release/chime-cpu", "usr/lib/chime/chime-cpu", 0o755),
        (build / "addon/libchime.so", "usr/lib/fcitx5/libchime.so", 0o755),
        (ROOT / "LICENSE", "usr/share/licenses/chime-fcitx5/LICENSE", 0o644),
    ]
    files.extend(
        (
            ROOT / f"linux/fcitx5/{kind}.conf",
            f"usr/share/fcitx5/{kind}/chime.conf",
            0o644,
        )
        for kind in ("addon", "inputmethod")
    )
    files.extend(
        (ROOT / "linux/systemd" / name, f"usr/lib/systemd/user/{name}", 0o644)
        for name in ("chime-cpu.socket", "chime-cpu@.service")
    )
    files.extend(
        (assets / name, f"usr/share/chime/{name}", 0o644) for name in RESOURCES
    )

    for source, relative, _ in files:
        if not source.is_file():
            raise FileNotFoundError(f"Missing package input: {source}")
        target = destination / relative
        if target.is_symlink() or not target.resolve().is_relative_to(destination):
            raise ValueError(f"Package path escapes staging directory: {target}")

    for source, relative, mode in files:
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
        target.chmod(mode)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    phases = parser.add_subparsers(dest="phase", required=True)
    build = phases.add_parser("build", help="compile and test the keyboard")
    staging = phases.add_parser("stage", help="populate a package root")
    for phase in (build, staging):
        phase.add_argument("--build-dir", type=Path, required=True)
        phase.add_argument("--assets", type=Path, required=True, help="verified assets")
    staging.add_argument("--destdir", type=Path, required=True)
    args = parser.parse_args()

    build_dir = args.build_dir.resolve()
    assets = args.assets.resolve()
    verify(assets)
    if args.phase == "build":
        subprocess.run(
            [ROOT / "linux/build.sh", build_dir, assets], cwd=ROOT, check=True
        )
    else:
        destination = args.destdir.resolve()
        if destination in {Path("/"), Path("/usr")}:
            parser.error("--destdir must be a staging directory")
        try:
            stage(build_dir, assets, destination)
        except (OSError, ValueError) as error:
            parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
