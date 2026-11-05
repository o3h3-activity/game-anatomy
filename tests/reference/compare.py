#!/usr/bin/env python3
"""Build the pinned stock C hasher, then compare the synthetic Rust fixtures."""

import hashlib
import io
import os
from pathlib import Path
import shlex
import subprocess
import tarfile
import urllib.request

REVISION = "1433173220a7eaede6a9ed7a18e94117be1821e0"
ARCHIVE_SHA256 = "da635153d2dab228f3a3ef672bae56a7a6e5f57f1aacd420133521c5d3768cec"
ROOT = Path(__file__).resolve().parents[2]
BUILD = ROOT / "target" / "rcheevos-reference"


def main():
    BUILD.mkdir(parents=True, exist_ok=True)
    archive = BUILD / f"{REVISION}.tar.gz"
    if not archive.exists():
        url = f"https://codeload.github.com/RetroAchievements/rcheevos/tar.gz/{REVISION}"
        with urllib.request.urlopen(url, timeout=60) as response:
            data = response.read()
    else:
        data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != ARCHIVE_SHA256:
        raise SystemExit("rcheevos archive checksum mismatch; refusing to compile")
    archive.write_bytes(data)

    # Re-extract verified bytes on every run; never compile a modified cached tree.
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as source:
        source.extractall(BUILD, filter="data")
    source = BUILD / f"rcheevos-{REVISION}"
    binary = BUILD / "rc-hash"
    subprocess.run(
        [
            *shlex.split(os.environ.get("CC", "cc")),
            "-std=c99", "-O2", "-D_POSIX_C_SOURCE=200809L",
            "-include", "strings.h",
            "-DRC_HASH_NO_ENCRYPTED", "-DRC_HASH_NO_ZIP", "-DRC_HASH_NO_ROM",
            "-I", str(source / "include"),
            str(ROOT / "tests" / "reference" / "hash.c"),
            str(source / "src" / "rc_compat.c"),
            *(str(source / "src" / "rhash" / name) for name in (
                "hash.c", "hash_disc.c", "cdreader.c", "md5.c",
            )),
            "-o", str(binary),
        ],
        check=True,
        cwd=ROOT,
    )
    print(f"Comparing against rcheevos {REVISION} (verified SHA-256)", flush=True)
    subprocess.run(
        ["cargo", "test", "--test", "hashing", "compatibility::", "--", "--nocapture"],
        check=True,
        cwd=ROOT,
        env={**os.environ, "RCHEEVOS_REFERENCE": str(binary)},
    )


if __name__ == "__main__":
    main()
