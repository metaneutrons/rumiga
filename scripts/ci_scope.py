"""Select the smaller CI run only for a known, nonempty documentation diff."""
import os
import re
import subprocess

DOCUMENTS = {
    b"README.md", b"ARCHITECTURE.md", b"CI.md", b"AGENTS.md", b"CONTRIBUTING.md",
    b"REVIEWING.md", b"evidence/README.md", b".github/pull_request_template.md",
}


def is_document(path):
    return (
        path in DOCUMENTS
        or (path.startswith(b"docs/") and path.endswith(b".md"))
        or (path.startswith(b".github/ISSUE_TEMPLATE/") and path.endswith((b".yml", b".yaml")))
    )


def docs_only(event, base):
    if event not in {"pull_request", "push"} or not re.fullmatch(r"[0-9a-f]{40}", base) or not base.strip("0"):
        return False

    # Compare the checked-out merge result with the base. Include both sides
    # of renames so moving source into docs cannot hide the deletion.
    result = subprocess.run(
        ["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD", "--"],
        stdout=subprocess.PIPE,
        check=False,
    )
    if result.returncode or not result.stdout:
        return False
    return all(map(is_document, result.stdout.removesuffix(b"\0").split(b"\0")))


if __name__ == "__main__":
    selected = docs_only(os.environ["GITHUB_EVENT_NAME"], os.environ.get("BASE_SHA", ""))
    print(f"docs_only={str(selected).lower()}")
