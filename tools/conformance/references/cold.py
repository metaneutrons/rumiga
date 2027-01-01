"""Frozen workloads. Verify private inputs before starting either CPU recorder."""

import argparse
import dataclasses
import hashlib
import os
import shutil
import sys
import tempfile
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
CASES = HERE.parent / "cases"
TARGET = HERE.parents[2] / "target"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def definitions():
    matrix = tomllib.loads((CASES / "matrix.toml").read_text())
    reserved = tomllib.loads((CASES / "holdouts.toml").read_text())
    for group in ("media", "case"):
        if matrix[group].keys() & reserved[group].keys():
            raise ValueError("Duplicate identity")
        matrix[group].update(reserved[group])
    media = matrix["media"]
    if len(set(media.values())) != len(media) or any(
        len(bytes.fromhex(value)) != 32 for value in media.values()
    ):
        raise ValueError("Duplicate or invalid media digest")
    seen = set()
    for name, c in matrix["case"].items():
        if c["board"] not in ("a500", "a600", "a1200") or c["disk"] not in media:
            raise ValueError(name)
        points = c["checkpoints"]
        if points[0] != 1 or points != sorted(set(points)):
            raise ValueError(name)
        if name in reserved["case"]:
            family = "020" if c["board"] == "a1200" else "000"
            seen.add(family)
            if any(
                row["disk"] == c["disk"]
                for other, row in matrix["case"].items()
                if other != name
            ):
                raise ValueError("Holdout reused")
        if "input" in c:
            key = c["input"]
            path = CASES / "inputs" / (key + ".input")
            if digest(path) != matrix["inputs"][key]:
                raise ValueError(f"{name}: input digest")
        mounted = True
        last = 0
        for field, disk in c.get("swaps", []):
            if (
                not last < field < points[-1]
                or field not in points
                or bool(disk) == mounted
                or disk not in (0, 1, 2, 6)
            ):
                raise ValueError(f"{name}: invalid swap")
            last, mounted = field, bool(disk)
    if seen != {"000", "020"}:
        raise ValueError("Missing CPU family")
    return matrix, reserved["case"]


def resolve(matrix, c):
    keys = {c["board"], c["disk"]}
    keys.update(f"ssd{n}" for _, n in c.get("swaps", []) if n)
    return resolve_media(matrix, keys)


def resolve_media(matrix, keys):
    files = {}
    for key in sorted(keys):
        var = "RUMIGA_MEDIA_" + key.upper()
        path = Path(os.environ.get(var, "")).resolve()
        if not path.is_file():
            raise FileNotFoundError(f"Set {var} to {key}")
        if digest(path) != matrix["media"][key]:
            raise ValueError(f"{var}: unexpected SHA-256")
        files[key] = path
    return files


def record_case(run, args, c, files):
    record = run.record
    model = getattr(record, c["board"].upper())
    machine = dataclasses.replace(
        model, rom=files[c["board"]], slow_kib=c.get("slow_kib", 0)
    )
    end = c["checkpoints"][-1]
    fields = args.prefix if args.prefix is not None else end
    if not 1 <= fields <= end:
        raise ValueError("Invalid field limit")
    disk = files[c["disk"]]
    for n in (2, 6):
        if f"ssd{n}" in files:
            os.environ[f"RUMIGA_SUPER_STARDUST_DISK{n}_ADF"] = str(files[f"ssd{n}"])
    TARGET.mkdir(exist_ok=True)
    if shutil.disk_usage(TARGET).free < fields * 16 * 1024**2 + 1024**3:
        raise ValueError("Insufficient space for full CPU recording")
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        root = Path(tmp)
        events = None
        if "input" in c:
            lines = (
                (CASES / "inputs" / (c["input"] + ".input")).read_text().splitlines()
            )
            selected = [l for l in lines[1:] if int(l.split()[0]) < fields]
            if selected:
                events = root / "actions.input"
                events.write_text("\n".join([lines[0], *selected]) + "\n")
        replay = record.Replay(
            events,
            fields,
            "",
            swaps=tuple((f, n) for f, n in c.get("swaps", []) if f < fields),
        )
        if args.engine == "win":
            run.verify_build()
            if machine.slow_kib:
                import winuae

                build = args.ref.resolve() / "target/winuae"
                probe = (build / "src/rumiga.inc").read_text()
                key = "|| p.bogomem.size\n"
                if probe.count(key) != 1:
                    raise ValueError("Unexpected WinUAE profile validation")
                # The stock builder explicitly rejects any slow RAM.
                # Change its assertion only, keeping a strict size check.
                (root / "rumiga.inc").write_text(
                    probe.replace(key, "|| p.bogomem.size != 524288\n")
                )
                winuae.instrument(build, root, lambda _, s: s, ("newcpu",))
                run.BINARY = root / "winuae"
            binary = run.BINARY
            extra = run.Extra(
                settings=(f"bogomem_size={machine.slow_kib // 256}",),
                synchronous_denise=True,
            )
            trace = run.capture(root, root, machine, disk, replay, False, extra)
        else:
            import fsuae

            if not args.archive:
                raise ValueError("Supply the pinned FS-UAE archive")
            fsuae.compile_reference(sys.modules["build"], args.archive, root)
            record.OUT = root
            binary = record.reference_binary()
            record.record(root, machine, disk, replay)
            trace = root / record.reference_name(False)
        # Re-read native field markers without materializing the full stream.
        markers = []
        with trace.open("rb") as stream:
            while data := stream.read(record.ROW.size * 8192):
                for f, count, *_ in record.ROW.iter_unpack(data):
                    if f:
                        if f != len(markers) + 1 or (markers and count < markers[-1]):
                            raise ValueError("Lost or reordered field")
                        markers.append(count)
        if len(markers) != fields:
            raise ValueError("Truncated recording")
        print(
            args.case,
            args.engine,
            "MEASURED",
            fields,
            "binary",
            digest(binary),
            "CPU",
            digest(trace),
        )
        print(
            "dispatches", {n: markers[n - 1] for n in c["checkpoints"] if n <= fields}
        )
        if args.keep:
            dest = TARGET / "private" / f"{args.case}-{args.engine}-{fields}.bin"
            dest.parent.mkdir(exist_ok=True)
            os.link(trace, dest)


def main():
    matrix, reserved = definitions()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", nargs="?", choices=matrix["case"])
    parser.add_argument("--engine", choices=["win", "fs"])
    parser.add_argument("--ref", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--prefix", type=int)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--qualification", action="store_true")
    args = parser.parse_args()
    if not args.case:
        if args.engine:
            parser.error("Choose one case")
        for name, c in matrix["case"].items():
            try:
                resolve(matrix, c)
            except FileNotFoundError as e:
                print(name, "SKIP", e)
            else:
                print(name, "VERIFIED")
        return
    c = matrix["case"][args.case]
    files = resolve(matrix, c)
    if not args.engine:
        print(args.case, "VERIFIED")
        return
    if not args.ref or (
        args.case in reserved and (not args.qualification or args.prefix is not None)
    ):
        parser.error("Provide --ref. Reserve runs require full --qualification.")
    sys.path[:0] = [str(HERE), str(args.ref.resolve() / "scripts/winuae")]
    import run

    record_case(run, args, c, files)


if __name__ == "__main__":
    main()
