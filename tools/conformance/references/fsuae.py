"""Build the unmodified FS-UAE release with dispatch and field observers only."""

import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import uae

SHA256 = "f3d3cb8d3df34b0b0125c45a5a3e187ff71050be5dc8455cc4505c0380269117"


def compile_reference(builder, archive, root, extra=None):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256:
        raise ValueError("Expected FS-UAE 3.2.35 .tar.xz")
    source = root / "fs-uae-3.2.35"
    if source.exists():
        raise FileExistsError(source)
    with tarfile.open(archive) as release:
        release.extractall(root, filter="data")
    for name, probe in builder.PROBES.items():
        shutil.copyfile(probe, source / "src" / name)
    cpu = source / "src/newcpu.cpp"
    builder.insert(
        cpu,
        "#ifndef CPUEMU_11\n\nstatic void m68k_run_1 (void)",
        '#include "rumiga.inc"\n',
    )
    builder.insert(
        cpu,
        "r->opcode = r->ir;\n\n#if DEBUG_CD32CDTVIO",
        "rumiga_dispatch();\n                ",
    )
    builder.insert(
        cpu,
        "r->opcode = regs.irc;\n#if 0\n\t\t\t\tprevopcode = r->opcode;",
        "rumiga_dispatch();\n\t\t\t\t",
    )
    builder.insert(
        source / "src/fs-uae/main.c",
        "fs_uae_record_frame(g_fs_uae_frame);",
        "extern int rumiga_sample(unsigned int);\n    if (rumiga_sample(g_fs_uae_frame)) fs_emu_quit();\n    ",
    )
    env = os.environ.copy()
    make = ["make", "-j4"]
    if sys.platform == "darwin":

        def brew(package):
            return subprocess.check_output(
                ["brew", "--prefix", package], text=True
            ).strip()

        gettext, sdl = brew("gettext"), brew("sdl2")
        env.update(
            PATH=f"{gettext}/bin:{env['PATH']}",
            CPPFLAGS=f"-I{gettext}/include",
            LDFLAGS=f"-L{gettext}/lib",
            CFLAGS="-O1",
            CXXFLAGS="-O1 -Wno-c++11-narrowing",
        )
        make.extend(
            [f"CC=clang -I{sdl}/include/SDL2", f"CXX=clang++ -I{sdl}/include/SDL2"]
        )
    (source / "gen").mkdir(exist_ok=True)
    subprocess.run(
        ["./configure", f"--prefix={root}/local", "--disable-jit", "--disable-jit-fpu"],
        cwd=source,
        env=env,
        check=True,
    )
    subprocess.run(make, cwd=source, env=env, check=True)
    if extra:
        baseline = root / "plain" / source.name
        (baseline / "src").mkdir(parents=True)
        shutil.copy2(source / "fs-uae", baseline / "fs-uae")
        for probe in builder.PROBES:
            shutil.copyfile(source / "src" / probe, baseline / "src" / probe)
        extra(source / "src")
        subprocess.run(make, cwd=source, env=env, check=True)


def capture(record, root, program, tail):
    from winuae import media

    with tempfile.TemporaryDirectory(dir=root) as path:
        directory = Path(path)
        profile, disk = media(directory, record.A500, program, tail, record.ADF_SIZE)
        record.record(directory, profile, disk, record.Replay(None, 1, ""))
        return (directory / record.reference_name(False)).read_bytes()


def repeat(record, root, name, program, tail):
    first = capture(record, root, program, tail)
    uae.repeat(
        first,
        capture(record, root, program, tail),
        f"{name}: unstable FS-UAE dispatch trace",
    )
    return first


def compare(record, root):
    import interrupts

    record.OUT = root
    different = False
    for name, program, tail, pc, start, _, _, handler in interrupts.entry_programs():
        first = repeat(record, root, name, program, tail)
        different |= uae.call(
            "cpu.fs_entry", name=name, cpu=first, pc=pc, start=start, handler=handler
        )
    for name, program, tail in interrupts.programs():
        first = repeat(record, root, name, program, tail)
        fixture = HERE.parent / "cases/interrupts" / f"{name}.txt"
        different |= uae.call(
            "cpu.fs_case", name=name, cpu=first, fixture=fixture.read_text()
        )
    return int(different)


def main(checkout, archive):
    sys.path[:0] = [str(HERE), str(checkout / "scripts/fsuae")]
    import build
    import record

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        root = Path(path)
        compile_reference(build, archive, root)
        return compare(record, root)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("Pass a trusted Rumiga checkout and the 3.2.35 source archive")
    sys.exit(main(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()))
