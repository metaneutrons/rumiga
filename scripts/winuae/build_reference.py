# SPDX-License-Identifier: GPL-3.0-only
"""Build a private WinUAE Unix reference from a pinned Git snapshot."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess  # nosec B404
import sys
import tarfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "uae"))
import audio  # noqa: E402

OUT = HERE.parents[1] / "target/winuae"
REVISION = "07491870b61a20a4b6febf977dacbc2bec25437e"
UPSTREAM = "https://github.com/tonioni/WinUAE.git"
COMMON = HERE.parent / "uae/probe.inc"
PROBE = HERE / "probe.inc"
AUDIO = HERE.parent / "uae/audio.inc"
BINARY = OUT / "build/winuae"
STAMP = OUT / "build/reference.sha256"


def fingerprint():
    digest = hashlib.sha256()
    for path in (Path(__file__), Path(audio.__file__), COMMON, PROBE, AUDIO, BINARY):
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def verify_build():
    if not BINARY.is_file() or not STAMP.is_file() or STAMP.read_text().strip() != fingerprint():
        raise ValueError("Missing or stale WinUAE build. Run scripts/winuae/build_reference.py")


# The nosec and nosemgrep notes below cover argument lists without a shell.
# They contain constants and the paths that the local user passed in.
def snapshot(repo, source):
    if repo is None:
        repo = OUT / "upstream"
        subprocess.run(["git", "init", "-q", repo], check=True)  # nosec B603 B607
        subprocess.run(["git", "-C", repo, "fetch", "--no-tags", "--depth=1",  # nosec B603 B607
                        UPSTREAM, REVISION], check=True)
    source.mkdir()
    with subprocess.Popen(["git", "-C", repo, "archive", REVISION],  # nosec B603 B607
                          stdout=subprocess.PIPE) as git:
        with tarfile.open(fileobj=git.stdout, mode="r|") as archive:
            archive.extractall(source, filter="data")
        if git.wait():
            raise ValueError(f"Cannot export WinUAE {REVISION} from {repo}")


def insert(path, anchor, code):
    source = path.read_text()
    if source.count(anchor) != 1:
        raise ValueError(f"Unexpected WinUAE hook location in {path}: {anchor!r}")
    path.write_text(source.replace(anchor, code + anchor))


def instrument(source):
    shutil.copyfile(COMMON, source / "rumiga-common.inc")
    shutil.copyfile(PROBE, source / "rumiga.inc")
    shutil.copyfile(AUDIO, source / "rumiga-audio.inc")
    audio.instrument(insert, source / "audio.cpp", "WinUAE")
    cpu = source / "newcpu.cpp"
    insert(cpu, "#ifndef CPUEMU_13\n", '#include "rumiga.inc"\n')
    for opcode in ("r->ir;\n\n#if DEBUG_CD32CDTVIO", "regs.irc;\n#if 0\n\t\t\t\tprevopcode"):
        insert(cpu, "r->opcode = " + opcode, "rumiga_ce_dispatch();\n\t\t\t\t")
    custom = source / "custom.cpp"
    # Sample the hardware rollover, even when the display renders more often.
    insert(custom, "if (normal) {\n\t\tif (savestate_check())", """
    extern void rumiga_boundary(uae_u32);
    if (normal) rumiga_boundary(vsync_counter + 1);
    """)
    insert(custom, "bool frameok = framewait();", """
    extern void rumiga_video(uae_u32);
    rumiga_video(vsync_counter);
    """)


def configure(source):
    disabled = ("QT_UI", "INTEGRATED_QT_UI", "NATIVE_HARDDRIVES", "PRINTER_EMULATION",
                "LUA", "UAENET_PCAP", "FFMPEG", "CHD")
    args = ["cmake", "-G", "Ninja", "-S", source, "-B", BINARY.parent,
            "-DCMAKE_BUILD_TYPE=Release", *(f"-DWINUAE_UNIX_WITH_{key}=OFF" for key in disabled)]
    if sys.platform == "darwin":
        version = subprocess.check_output(  # nosec B603
            ["/usr/bin/sw_vers", "-productVersion"], text=True).strip()
        args.append("-DCMAKE_OSX_DEPLOYMENT_TARGET=" + ".".join(version.split(".")[:2]))
    # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
    subprocess.run(args, check=True)  # nosec B603
    subprocess.run(["cmake", "--build", BINARY.parent, "--target", "winuae_unix",  # nosec B603 B607
                    "-j", "6"], check=True)
    STAMP.write_text(fingerprint() + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, help="local WinUAE Git repository containing the pin")
    args = parser.parse_args()
    if sys.byteorder != "little":
        parser.error("The reference writer requires a little-endian host")
    OUT.mkdir(parents=True, exist_ok=True)
    source = OUT / "src"
    if source.exists() or BINARY.parent.exists():
        parser.error(f"Move the previous src and build directories aside first in {OUT}")
    snapshot(args.repo, source)
    instrument(source)
    configure(source)


if __name__ == "__main__":
    main()
