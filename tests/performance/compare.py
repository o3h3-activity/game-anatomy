#!/usr/bin/env python3
"""Compare release Rust hashing/metadata with pinned stock rcheevos readers."""

import argparse
from dataclasses import dataclass
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import platform
import shutil
import statistics
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BUILD = ROOT / "target" / "performance"
MIB = 1024 * 1024
CONSOLES = {
    "auto": 0, "snes": 3, "gb": 4, "gba": 5, "gbc": 6, "nes": 7,
    "ps1": 12, "nds": 18, "ps2": 21, "saturn": 39, "psp": 41,
}


@dataclass(frozen=True)
class Case:
    name: str
    path: Path
    platform: str
    mode: str = "hash"
    expected: str | None = None


def both16(value):
    return struct.pack("<H", value) + struct.pack(">H", value)


def both32(value):
    return struct.pack("<I", value) + struct.pack(">I", value)


def record(name, lba, size, flags=0):
    data = bytearray((33 + len(name) + 1) // 2 * 2)
    data[0] = len(data)
    data[2:10] = both32(lba)
    data[10:18] = both32(size)
    data[18:25] = bytes([126, 1, 1, 0, 0, 0, 0])
    data[25] = flags
    data[28:32] = both16(1)
    data[32] = len(name)
    data[33:33 + len(name)] = name

    return data


def sparse_file(path, prefix, size):
    with path.open("wb") as output:
        output.truncate(size)
        output.write(prefix)

    return path


def iso(path, files, root_size=2048):
    """Use the same ISO record conventions as tests/common/mod.rs."""
    directories = {""}

    for name in files:
        components = name.split("/")[:-1]
        directories.update("/".join(components[:i]) for i in range(1, len(components) + 1))

    directory_lbas, file_lbas = {}, {}
    sizes = {name: root_size if name == "" else 2048 for name in directories}
    next_lba = 20

    for name in sorted(directories):
        directory_lbas[name] = next_lba
        next_lba += math.ceil(sizes[name] / 2048)

    for name, (_, size) in files.items():
        file_lbas[name] = next_lba
        next_lba += max(1, math.ceil(size / 2048))

    with path.open("wb") as output:
        output.truncate(max(24, next_lba) * 2048)

        pvd = bytearray(2048)
        pvd[0:7] = b"\x01CD001\x01"
        pvd[80:88] = both32(next_lba)
        pvd[120:124] = both16(1)
        pvd[124:128] = both16(1)
        pvd[128:132] = both16(2048)
        pvd[156:190] = record(b"\0", directory_lbas[""], root_size, 2)
        pvd[881] = 1

        output.seek(16 * 2048)
        output.write(pvd)
        output.write(b"\xffCD001\x01" + bytes(2041))

        for name in sorted(directories):
            parent = name.rpartition("/")[0]
            records = [record(b"\0", directory_lbas[name], sizes[name], 2),
                       record(b"\1", directory_lbas[parent], sizes[parent], 2)]

            for child in sorted(directories):
                if child and child.rpartition("/")[0] == name:
                    records.append(record(child.rpartition("/")[2].encode(), directory_lbas[child], sizes[child], 2))

            for child, (_, size) in files.items():
                if child.rpartition("/")[0] == name:
                    records.append(record((child.rpartition("/")[2] + ";1").encode(), file_lbas[child], size))

            data = b"".join(records)
            assert len(data) <= 2048
            output.seek(directory_lbas[name] * 2048)
            output.write(data)

        for name, (prefix, size) in files.items():
            assert len(prefix) <= size
            output.seek(file_lbas[name] * 2048)
            output.write(prefix)

    return path


def raw_image(cooked, path):
    sync = bytes([0] + [255] * 10 + [0])

    with cooked.open("rb") as source, path.open("wb") as output:
        sector_index = 0

        while block := source.read(32 * 2048):
            frames = bytearray(len(block) // 2048 * 2352)

            for i in range(len(block) // 2048):
                offset = i * 2352
                frames[offset:offset + 12] = sync
                address = sector_index + i + 150
                for field, value in enumerate((address // (60 * 75), address // 75 % 60, address % 75)):
                    frames[offset + 12 + field] = (value // 10 << 4) | (value % 10)
                frames[offset + 15] = 2
                frames[offset + 24:offset + 24 + 2048] = block[i * 2048:(i + 1) * 2048]

            output.write(frames)
            sector_index += len(block) // 2048

    return path


def sparse_md5(parts, initial=b""):
    digest = hashlib.md5(initial)
    zeros = bytes(MIB)

    for prefix, size in parts:
        digest.update(prefix)
        remaining = size - len(prefix)

        while remaining:
            count = min(remaining, len(zeros))
            digest.update(zeros[:count])
            remaining -= count

    return digest.hexdigest()


def sfo():
    return (b"\0PSF" + struct.pack("<IIII", 0x101, 36, 44, 1)
            + struct.pack("<HHIII", 0, 0x204, 10, 12, 0)
            + b"DISC_ID\0ULUS12345\0\0\0")


def pbp(path, prefix, size):
    header = b"\0PBP" + struct.pack("<I8I", 0x10000, 40, *([40 + size] * 7))
    return sparse_file(path, header + prefix, 40 + size), header


def workloads(directory):
    cnf = (b"BOOT2 = cdrom0:\\SLUS_999.99;1\n", 2048)
    executable = (b"\x7fELF", 64 * MIB)
    ps2 = iso(directory / "ps2.iso", {"SYSTEM.CNF": cnf, "SLUS_999.99": executable})
    expected = sparse_md5([executable], b"SLUS_999.99")
    cases = [Case("ps2_iso_64m", ps2, "ps2", expected=expected),
             Case("ps2_raw_64m", raw_image(ps2, directory / "ps2.bin"), "ps2", expected=expected)]

    param = sfo()
    psp = iso(directory / "psp.iso", {"PSP_GAME/PARAM.SFO": (param, len(param)),
              "PSP_GAME/SYSDIR/EBOOT.BIN": (b"EBOOT", 64 * MIB)})
    cases.append(Case("psp_eboot_64m", psp, "psp", expected=sparse_md5([(param, len(param)), (b"EBOOT", 64 * MIB)])))

    big_sfo = iso(directory / "psp-big-sfo.iso", {"PSP_GAME/PARAM.SFO": (param, 64 * MIB),
                  "PSP_GAME/SYSDIR/EBOOT.BIN": (b"EBOOT", 2048)})
    psp_hash = sparse_md5([(param, 64 * MIB), (b"EBOOT", 2048)])
    cases.extend([Case("psp_sfo_64m_hash", big_sfo, "psp", expected=psp_hash),
                  Case("psp_sfo_64m_info", big_sfo, "psp", "info", psp_hash)])

    big_pbp, header = pbp(directory / "psp.pbp", param, 64 * MIB)
    pbp_hash = sparse_md5([(header + param, 64 * MIB)])
    cases.extend([Case("pbp_64m_hash", big_pbp, "psp", expected=pbp_hash),
                  Case("pbp_64m_info", big_pbp, "psp", "info", pbp_hash)])

    padded = iso(directory / "padded-directory.iso", {"SYSTEM.CNF": cnf, "SLUS_999.99": (b"\x7fELF", 2048)}, 64 * MIB)
    cases.append(Case("directory_64m", padded, "ps2", expected=sparse_md5([(b"\x7fELF", 2048)], b"SLUS_999.99")))

    for long_keys in (False, True):
        count, length = 32768, 32768
        keys = b"DISC_ID\0" + (b"A" * length + b"\0" if long_keys else b"A\0" + bytes(length - 1))
        key_offset = 20 + 16 * count
        payload = (b"\0PSF" + struct.pack("<IIII", 0x101, key_offset, key_offset + len(keys), count)
                   + struct.pack("<HHIII", 8, 0x204, 10, 12, 0) * (count - 1)
                   + struct.pack("<HHIII", 0, 0x204, 10, 12, 0) + keys + b"ULUS12345\0\0\0")
        label = "long" if long_keys else "short"
        image, header = pbp(directory / f"keys-{label}.pbp", payload, len(payload))
        cases.append(Case(f"sfo_{label}_keys_info", image, "psp", "info", hashlib.md5(header + payload).hexdigest()))

    nes = sparse_file(directory / "cartridge.nes", b"NES\x1a" + bytes(12), 4 * MIB + 16)
    snes = sparse_file(directory / "cartridge.sfc", b"", 4 * MIB)
    cartridge_hash = sparse_md5([(b"", 4 * MIB)])
    cases.extend([Case("nes_4m", nes, "nes", expected=cartridge_hash),
                  Case("snes_4m", snes, "snes", expected=cartridge_hash)])

    header = bytearray(512)

    for offset, value in [(0x20, 512), (0x2c, 2048), (0x30, 2560), (0x3c, 2048), (0x68, 4608)]:
        struct.pack_into("<I", header, offset, value)

    nds = sparse_file(directory / "cartridge.nds", header, 512 * MIB)
    nds_hash = hashlib.md5(header[:0x160] + bytes(4096 + 0xa00)).hexdigest()
    cases.extend([Case("nds_512m_hash", nds, "nds", expected=nds_hash),
                  Case("nds_512m_info", nds, "nds", "info", nds_hash)])

    return cases


def reference_module():
    spec = importlib.util.spec_from_file_location("rcheevos_reference", ROOT / "tests/reference/compare.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build_rust():
    result = subprocess.run(["cargo", "build", "--release", "--locked", "--bench", "performance", "--message-format=json"],
                            cwd=ROOT, capture_output=True, text=True)
    artifacts = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]

    if result.returncode:
        diagnostics = [item["message"]["rendered"] for item in artifacts
                       if item.get("reason") == "compiler-message" and item["message"].get("rendered")]
        raise SystemExit("".join(diagnostics) + result.stderr + f"cargo build failed with exit status {result.returncode}")

    return Path(next(item["executable"] for item in artifacts if item.get("reason") == "compiler-artifact"
                     and item["target"]["name"] == "performance" and item.get("executable")))


def sample(binary, case, iterations, reference=False):
    args = (["--benchmark", str(CONSOLES[case.platform]), str(case.path), str(iterations)] if reference
            else [case.mode, case.platform, str(case.path), str(iterations)])
    result = subprocess.run([str(binary), *args], capture_output=True, text=True, timeout=120)

    if result.returncode:
        raise RuntimeError(result.stderr.strip() or f"exit status {result.returncode}")

    return json.loads(result.stdout)


def compare(cases, engines, samples):
    rows = []

    for case in cases:
        available = {name: binary for name, binary in engines.items() if name != "rcheevos" or case.mode == "hash"}
        calibration, failures = {}, {}
        expected = case.expected

        for name, binary in available.items():
            try:
                reading = sample(binary, case, 1, name == "rcheevos")
            except (RuntimeError, subprocess.TimeoutExpired) as error:
                failures[name] = {"error": str(error)}
                continue

            expected = expected or reading["identity_md5"]
            if reading["identity_md5"] != expected:
                raise SystemExit(f"{case.name}/{name}: identity mismatch {reading['identity_md5']} != {expected}")
            calibration[name] = reading

        longest = max((r["elapsed_ns"] for r in calibration.values()), default=20_000_000)
        iterations = max(1, min(1000, math.ceil(20_000_000 / max(1, longest))))
        measurements = {name: [] for name in calibration}

        for index in range(samples):
            order = list(calibration)
            if index % 2:
                order.reverse()

            for name in order:
                reading = sample(available[name], case, iterations, name == "rcheevos")
                if reading["identity_md5"] != expected:
                    raise SystemExit(f"{case.name}/{name}: identity changed")
                measurements[name].append(reading)

        metrics = dict(failures)

        for name, readings in measurements.items():
            times = [r["elapsed_ns"] / r["iterations"] / 1e6 for r in readings]
            rss = [r["peak_rss_kib"] / 1024 for r in readings if r["peak_rss_kib"] is not None]
            metrics[name] = {"median_ms": statistics.median(times), "min_ms": min(times), "max_ms": max(times),
                             "median_peak_rss_mib": statistics.median(rss) if rss else None, "iterations": iterations}

        row = {"case": case.name, "mode": case.mode, "platform": case.platform, "identity_md5": expected, "engines": metrics}
        rows.append(row)

        display = "; ".join(f"{name}: {value['median_ms']:.3f} ms, "
                            + (f"{value['median_peak_rss_mib']:.2f} MiB" if value["median_peak_rss_mib"] is not None
                               else "peak RSS unavailable")
                            if "median_ms" in value else f"{name}: {value}" for name, value in metrics.items())
        print(f"{case.name}: {display}", flush=True)

    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust", type=Path, help="Prebuilt Rust performance driver; otherwise build release")
    parser.add_argument("--old-rust", type=Path, help="Previously preserved Rust performance driver")
    parser.add_argument("--save-rust", type=Path, help="Preserve the current Rust driver for a later --old-rust comparison")
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--case", action="append", help="Run only this named synthetic case (repeatable)")
    parser.add_argument("--local-image", action="append", default=[], metavar="PLATFORM=PATH")
    parser.add_argument("--output", type=Path, help="Save full JSON measurements")
    args = parser.parse_args()

    if args.samples < 1:
        parser.error("--samples must be positive")

    if args.save_rust and args.old_rust and args.save_rust.resolve() == args.old_rust.resolve():
        parser.error("--save-rust would overwrite the --old-rust baseline before it is measured")

    BUILD.mkdir(parents=True, exist_ok=True)
    reference = reference_module()
    engines = {"rust": args.rust.resolve() if args.rust else build_rust(), "rcheevos": reference.build_reference()}

    if args.save_rust:
        saved = args.save_rust.resolve()
        saved.parent.mkdir(parents=True, exist_ok=True)
        if saved != engines["rust"]:
            shutil.copy2(engines["rust"], saved)
        engines["rust"] = saved

    if args.old_rust:
        engines = {"old_rust": args.old_rust.resolve(), **engines}

    with tempfile.TemporaryDirectory(prefix="fixtures-", dir=BUILD) as directory:
        cases = workloads(Path(directory))

        if args.case:
            unknown = set(args.case) - {case.name for case in cases}
            if unknown:
                parser.error(f"unknown cases: {', '.join(sorted(unknown))}")
            cases = [case for case in cases if case.name in args.case]

        for index, value in enumerate(args.local_image):
            selector, separator, path = value.partition("=")
            if not separator or selector not in CONSOLES:
                parser.error("--local-image requires PLATFORM=PATH")
            cases.append(Case(f"local_{index + 1}_{selector}", Path(path).resolve(), selector))

        rows = compare(cases, engines, args.samples)

    report = {"rcheevos_revision": reference.REVISION, "rcheevos_c_flags": "-std=c99 -O2; stock file/CD readers; ZIP/encryption disabled",
              "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
              "host": platform.platform(), "samples": args.samples,
              "method": "one untimed warmup per fresh process; internal elapsed time excludes startup; alternating engine order; warm-cache medians; whole-process peak RSS",
              "engines": {name: str(binary) for name, binary in engines.items()}, "results": rows}

    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")

    errors = [(row["case"], name) for row in rows for name, result in row["engines"].items() if "error" in result]
    if errors:
        raise SystemExit(f"Benchmark failures (not comparable timings): {errors}")


if __name__ == "__main__":
    main()
