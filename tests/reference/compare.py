#!/usr/bin/env python3
"""Compare synthetic fixtures and optional local game files against pinned rcheevos."""

import argparse
import hashlib
import io
import os
from pathlib import Path
import shlex
import subprocess
import tarfile
import urllib.request

REVISION = "5af87f64e4ed649d6dca2bd7a51caf79b379a0da"
ARCHIVE_SHA256 = "d0f479a1908662dd1ddc888bf076466dfe1ac390305e3d6212f27908b5295869"
ROOT = Path(__file__).resolve().parents[2]
BUILD = ROOT / "target" / "rcheevos-reference"


def build_cli():
    target_dir = ROOT / "target"
    subprocess.run(
        ["cargo", "build", "--bin", "game-anatomy", "--target-dir", str(target_dir)],
        check=True,
        cwd=ROOT,
    )

    return target_dir / "debug" / f"game-anatomy{'.exe' if os.name == 'nt' else ''}"


def build_reference():
    """Build stock rcheevos readers from the checksum-verified pinned archive."""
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
            "-std=c99", "-O2", "-D_POSIX_C_SOURCE=200809L", "-D_DARWIN_C_SOURCE",
            "-include", "strings.h",
            "-DRC_HASH_NO_ENCRYPTED", "-DRC_HASH_NO_ZIP",
            "-I", str(source / "include"),
            str(ROOT / "tests" / "reference" / "hash.c"),
            str(source / "src" / "util" / "rc_compat.c"),
            str(source / "src" / "util" / "md5.c"),
            *(str(source / "src" / "hash" / name) for name in (
                "rc_hash.c", "rc_hash_disc.c", "rc_hash_rom.c", "rc_cdreader.c",
            )),
            "-o", str(binary),
        ],
        check=True,
        cwd=ROOT,
    )

    return binary


def saturn_images(images):
    """Exclude audio/later-track BINs, including when a CUE uses multiple FILEs."""
    excluded = set()
    for cue in images:
        if cue.suffix.lower() != ".cue":
            continue
        media = None
        for line in cue.read_text(encoding="utf-8-sig", errors="surrogateescape").splitlines():
            fields = line.split(None, 1)
            if len(fields) != 2:
                continue
            command, value = fields
            if command.upper() == "FILE":
                filename = value[1:].partition('"')[0] if value.startswith('"') else value.split()[0]
                media = (cue.parent / filename).resolve()
            elif command.upper() == "TRACK" and media is not None:
                # Only the first track in each file determines what a loose BIN starts with.
                track = value.split()
                if len(track) >= 2 and (track[0].lstrip("0") != "1" or track[1].upper() == "AUDIO"):
                    excluded.add(media)
                media = None

    for image in images:
        if image.suffix.lower() == ".bin":
            if image.resolve() in excluded:
                continue
            # Loose audio tracks have no CUE to identify them. Only probe the
            # possible sector-zero signature positions, never hash the audio.
            with image.open("rb") as stream:
                prefix = stream.read(40)
            if not any(prefix.startswith(b"SEGA SEGASATURN ", offset) for offset in (0, 8, 16, 24)):
                continue
        yield image


def compare_images(directory, reference, cli, name, selector, console_id, extensions):
    images = sorted(
        path for path in directory.rglob("*")
        if path.is_file() and path.suffix.lower() in extensions
    )
    if selector == "saturn":
        images = list(saturn_images(images))

    if not images:
        raise SystemExit(f"No {name} images found in {directory}")

    for image in images:
        expected = subprocess.check_output([str(reference), console_id, str(image)], text=True).strip()

        iterator_hash = expected
        if selector == "saturn" and image.suffix.lower() == ".bin" and image.stat().st_size <= 32 * 1024 * 1024:
            # Small BINs take the C iterator's generic path. Both Rust modes
            # still have to match the explicit console-39 reference above.
            with image.open("rb") as stream:
                iterator_hash = hashlib.file_digest(stream, "md5").hexdigest()

        for label, command, digest in (
            ("rcheevos auto", [str(reference), "0", str(image)], iterator_hash),
            ("Rust auto", [str(cli), "--", str(image)], expected),
            ("Rust explicit", [str(cli), "--platform", selector, "--", str(image)], expected),
        ):
            actual = subprocess.check_output(command, text=True).strip()

            if actual != digest:
                raise SystemExit(f"{image}: {label}: {actual} != expected: {digest}")
        if selector == "saturn":
            print(f"{image.relative_to(directory)}: {expected}", flush=True)

    print(f"{name}: {len(images)}/{len(images)} local images match (auto and explicit)", flush=True)


def compare_raw_cartridges(directory, reference, cli, name, selector, console_id, extension):
    images = sorted(
        path for path in directory.rglob("*")
        if path.is_file() and path.suffix.lower() in (extension, ".bin", ".rom", "")
    )

    if not images:
        raise SystemExit(f"No {name} ROMs found in {directory}")

    automatic = 0
    for image in images:
        expected = subprocess.check_output([str(reference), console_id, str(image)], text=True).strip()
        commands = [
            ("Rust explicit", [str(cli), "--platform", selector, "--", str(image)]),
        ]

        # The C iterator can also return a generic digest for .rom and
        # small .bin files without identifying their platform.
        suffix = image.suffix.lower()
        if suffix in (extension, ".rom") or (suffix == ".bin" and image.stat().st_size <= 32 * 1024 * 1024):
            commands.append(("rcheevos auto", [str(reference), "0", str(image)]))
        if suffix == extension:
            commands.append(("Rust auto", [str(cli), "--", str(image)]))
            automatic += 1

        for label, command in commands:
            actual = subprocess.check_output(command, text=True).strip()
            if actual != expected:
                raise SystemExit(f"{image}: {label}: {actual} != rcheevos {name}: {expected}")

    print(
        f"{name}: {len(images)}/{len(images)} local ROMs match (explicit; {automatic} also automatic)",
        flush=True,
    )


def compare_img(directory, reference, cli):
    images = sorted(
        path for path in directory.rglob("*")
        if path.is_file() and path.suffix.lower() == ".img"
    )

    if not images:
        raise SystemExit(f"No IMG files found in {directory}")

    for image in images:
        # rcheevos logs its unmapped-extension fallback on stderr; show it only on failure.
        reference_run = subprocess.run(
            [str(reference), "0", str(image)], capture_output=True, text=True
        )

        if reference_run.returncode != 0:
            raise SystemExit(f"{image}: rcheevos failed: {reference_run.stderr.strip()}")

        expected = reference_run.stdout.strip()
        actual = subprocess.check_output([str(cli), "--", str(image)], text=True).strip()

        if actual != expected:
            raise SystemExit(f"{image}: Rust auto: {actual} != rcheevos IMG fallback: {expected}")

    print(f"IMG: {len(images)}/{len(images)} local images match (automatic fallback)", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter", default="compatibility::", help="Cargo test name filter")
    platforms = {
        "nes": ("NES", "7", (".nes", ".fds")),
        "nds": ("Nintendo DS", "18", (".nds",)),
        "saturn": ("Sega Saturn", "39", (".cue", ".iso", ".bin")),
    }
    for selector, (name, _, extensions) in platforms.items():
        parser.add_argument(
            f"--{selector}-dir", type=Path,
            help=f"Also compare every {'/'.join(extensions)} image in the {name} directory",
        )
    parser.add_argument("--img-dir", type=Path, help="Also compare every .img file using the automatic fallback")
    raw_cartridges = {
        "atari2600": ("Atari 2600", "25", ".a26"),
        "sms": ("Master System", "11", ".sms"),
        "gg": ("Game Gear", "15", ".gg"),
    }
    for selector, (name, _, extension) in raw_cartridges.items():
        parser.add_argument(
            f"--{selector}-dir", type=Path,
            help=f"Also compare {extension}, .bin, .rom and extensionless files in the {name} ROM directory",
        )

    args = parser.parse_args()

    binary = build_reference()

    print(f"Comparing against rcheevos {REVISION} (verified SHA-256)", flush=True)

    subprocess.run(
        # A test-name filter makes cargo build the PyO3 cdylib's harness, which
        # links libpython; the bindings have no Rust tests, so exclude them.
        ["cargo", "test", "--workspace", "--exclude", "game-anatomy-python",
         args.filter, "--", "--nocapture"],
        check=True,
        cwd=ROOT,
        env={**os.environ, "RCHEEVOS_REFERENCE": str(binary)},
    )

    image_dirs = {selector: getattr(args, f"{selector}_dir") for selector in platforms}
    raw_dirs = {selector: getattr(args, f"{selector}_dir") for selector in raw_cartridges}
    if not (any(image_dirs.values()) or args.img_dir or any(raw_dirs.values())):
        return

    cli = build_cli()

    for selector, directory in image_dirs.items():
        if directory is not None:
            name, console_id, extensions = platforms[selector]
            compare_images(directory.resolve(), binary, cli, name, selector, console_id, extensions)

    if args.img_dir is not None:
        compare_img(args.img_dir.resolve(), binary, cli)

    for selector, directory in raw_dirs.items():
        if directory is not None:
            name, console_id, extension = raw_cartridges[selector]
            compare_raw_cartridges(directory.resolve(), binary, cli, name, selector, console_id, extension)


if __name__ == "__main__":
    main()
