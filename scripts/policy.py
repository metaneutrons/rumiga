"""Check local workspace invariants and classify a proposed integration tree."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib


def require(condition, reason):
    if not condition:
        raise SystemExit(reason)


def check_workspace():
    workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
    pin = tomllib.loads(Path("rust-toolchain.toml").read_text())["toolchain"]
    major, minor, _ = map(int, pin["channel"].split("."))
    msrv = workspace["package"]["rust-version"]
    require(msrv == f"{major}.{minor - 4}.0", "MSRV must be stable minus four minors")
    for pattern in workspace["members"]:
        for folder in Path().glob(pattern):
            path = folder / "Cargo.toml"
            member = tomllib.loads(path.read_text())
            require(member["package"]["rust-version"] == {"workspace": True}, str(path))
            require(member["lints"] == {"workspace": True}, str(path))
    return msrv


def docs_only(paths):
    # Fail closed for empty diffs, renames from code and build inputs.
    return bool(paths) and all(
        p.endswith(b".md") and (b"/" not in p or p.startswith(b"specs/"))
        for p in paths
    )


def message_ok(body):
    with tempfile.NamedTemporaryFile() as f:
        f.write(body)
        f.flush()
        result = subprocess.run(
            ["sh", "scripts/hooks/check-commit-message.sh", f.name],
            stderr=subprocess.PIPE, check=False,
        )
        return result.returncode == 0


def check_pull_request(base, head):
    message = os.environ["PR_TITLE"] + "\n\n" + os.environ["PR_BODY"]
    require(message_ok(message.encode()), "Invalid PR title or attribution")
    revisions = subprocess.check_output(["git", "rev-list", f"{base}..{head}"])
    for revision in revisions.decode().splitlines():
        body = subprocess.check_output(["git", "show", "-s", "--format=%B", revision])
        require(message_ok(body), f"Invalid commit message in {revision}")
    diff = subprocess.check_output(
        ["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD", "--"]
    )
    return docs_only(diff.rstrip(b"\0").split(b"\0"))


def main():
    require(docs_only([b"README.md", b"specs/a.md"]), "Docs classifier positive")
    for paths in ([], [b"Cargo.lock"], [b"README.md", b"src/lib.rs"], [b"src/a.md"]):
        require(not docs_only(paths), "Docs classifier negative")
    require(message_ok(b"feat(board): support overlays"), "Commit hook positive")
    require(not message_ok(b"untyped change"), "Commit hook negative")
    require(not message_ok(b"fix: timing\n\nCo-authored-by: Codex"), "Trailer negative")
    msrv = check_workspace()
    docs = False
    if os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
        docs = check_pull_request(os.environ["BASE"], os.environ["PR_HEAD"])
    output = os.environ.get("GITHUB_OUTPUT")
    values = f"docs={str(docs).lower()}\nmsrv={msrv}"
    if output:
        with open(output, "a", encoding="utf-8") as file:
            print(values, file=file)
    else:
        print(values, file=sys.stdout)


if __name__ == "__main__":
    main()
