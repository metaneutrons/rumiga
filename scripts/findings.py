"""Validate the evidence register and render a deterministic, offline index."""

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit

import tomllib

ROOT = Path(__file__).resolve().parents[1]
FOLDER = Path("tools/conformance/findings")
INDEX = Path("FINDINGS.md")
ID = re.compile(r"[A-Z][A-Z0-9]*-[0-9]{3,}")
KINDS = {
    "implementation-defect",
    "reference-defect",
    "reference-disagreement",
    "hardware-unknown",
    "measurement-defect",
    "missing-behavior",
    "architecture-debt",
}
STATES = {"open", "investigating", "blocked", "deferred", "resolved", "verified"}
SCOPES = {
    "current": "Current board",
    "exploratory": "Exploratory observations",
    "external": "External integrations",
}
VERDICTS = {"EXACT", "DIFFERENT", "UNOBSERVED", "SKIP", "ERROR", "MEASURED"}
REQUIRED = {
    "id",
    "title",
    "scope",
    "priority",
    "kind",
    "status",
    "profile",
    "baseline",
    "probe",
    "evidence",
    "first",
    "decision",
    "close_when",
    "results",
}
OPTIONAL = {"next", "test", "issues", "related", "resolution"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def string(value):
    return (
        isinstance(value, str)
        and value.strip() == value
        and bool(value)
        and "\n" not in value
    )


def check_link(root, link, *, test=False):
    require(string(link), f"invalid link {link!r}")
    if not test and link.startswith("https://"):
        url = urlsplit(link)
        require(
            url.hostname and not url.username and not url.password,
            f"invalid URL {link}",
        )
        return
    if test and link.startswith("m68k:"):
        require(
            re.fullmatch(r"m68k:(?:src|tests)/(?:\w+/)*\w+\.rs#\w+", link),
            f"invalid CPU test {link}",
        )
        return
    name, _, anchor = link.partition("#")
    path = (root / name).resolve()
    require(
        Path(name).parts
        and path.is_relative_to(root)
        and not Path(name).is_absolute()
        and ".." not in Path(name).parts
        and Path(name).parts[0] != "target"
        and path.is_file(),
        f"missing or nonportable path {link}",
    )
    if test:
        require(
            path.suffix == ".rs"
            and re.fullmatch(r"\w+", anchor)
            and re.search(
                r"#\[test\]\s*(?:#\[[^\n]+\]\s*)*fn\s+" + re.escape(anchor) + r"\s*\(",
                path.read_text(encoding="utf-8"),
            ),
            f"missing Rust test {link}",
        )
    elif anchor:
        headings = re.findall(
            r"^#+ (.+)$", path.read_text(encoding="utf-8"), re.MULTILINE
        )
        require(
            anchor
            in {re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-") for h in headings},
            f"missing heading {link}",
        )


def check_catalog(root, catalog):
    require(set(catalog) == {"references", "probes"}, "invalid catalog sections")
    for group in catalog.values():
        require(isinstance(group, dict) and group, "empty catalog group")
    for link in catalog["references"].values():
        check_link(root, link)
    for name, spec in catalog["probes"].items():
        require(
            isinstance(spec, dict)
            and set(spec) == {"guide", "command"}
            and string(spec["command"]),
            f"invalid probe {name}",
        )
        check_link(root, spec["guide"])
        # Commands are display-only. Never run text supplied by a record.
        if spec["guide"].startswith("https://") or spec["command"].startswith(
            "In DE25-Amiga "
        ):
            continue
        for script in re.findall(
            r"(?:^| )((?:tools|scripts)/[\w/.-]+\.py)\b", spec["command"]
        ):
            check_link(root, script)


def validate(root, record, catalog):
    require(
        REQUIRED <= record.keys() <= REQUIRED | OPTIONAL,
        f"missing {sorted(REQUIRED - record.keys())}, unknown {sorted(record.keys() - REQUIRED - OPTIONAL)}",
    )
    for key in record.keys() - {"results", "related", "issues"}:
        require(string(record[key]), f"invalid {key}")
    require(ID.fullmatch(record["id"]), "invalid ID")
    require(
        re.fullmatch("[0-9a-f]{40}", record["baseline"]), "expected full baseline SHA"
    )
    require(
        record["kind"] in KINDS and record["status"] in STATES, "invalid kind or status"
    )
    require(
        record["scope"] in SCOPES and record["priority"] in {"P0", "P1", "P2", "P3"},
        "invalid scope or priority",
    )
    require(record["probe"] in catalog["probes"], "unknown probe")
    results = record["results"]
    require(isinstance(results, dict) and results, "missing results")
    for reference, observation in results.items():
        require(reference in catalog["references"], f"unknown reference {reference}")
        require(
            string(observation)
            and observation.partition(" ")[0] in VERDICTS
            and string(observation.partition(" ")[2]),
            f"invalid observation for {reference}",
        )
    for key in ("issues", "related"):
        if key in record:
            items = record[key]
            require(
                isinstance(items, list)
                and items
                and all(map(string, items))
                and len(items) == len(set(items)),
                f"invalid {key}",
            )
    for issue in record.get("issues", []):
        require(
            re.fullmatch(
                r"https://github\.com/[\w.-]+/[\w.-]+/(issues|pull)/[1-9]\d*", issue
            ),
            f"invalid issue link {issue}",
        )
    check_link(root, record["evidence"])
    if "test" in record:
        check_link(root, record["test"], test=True)
    if record["status"] != "verified":
        require("next" in record, "missing next investigation")
    if record["status"] in {"resolved", "verified"}:
        require("resolution" in record, "missing resolution")
        if record["kind"] == "implementation-defect":
            require(
                "test" in record,
                "a fixed implementation defect needs a regression test",
            )
    if record["status"] == "verified":
        require("next" not in record, "verified findings cannot have pending steps")


def load(root):
    folder = root / FOLDER
    catalog = tomllib.loads((folder / "catalog.toml").read_text(encoding="utf-8"))
    check_catalog(root, catalog)
    records = {}
    for path in sorted(folder.glob("*.toml")):
        if path.name == "catalog.toml":
            continue
        try:
            row = tomllib.loads(path.read_text(encoding="utf-8"))
            validate(root, row, catalog)
            key = row["id"]
            require(key not in records, f"duplicate {key}")
            require(path.stem == key, "filename must match ID")
            records[key] = row
        except ValueError as exc:
            raise ValueError(f"{path.name}: {exc}") from exc
    require(records, "empty register")
    for key, row in records.items():
        for other in row.get("related", []):
            require(
                other != key and other in records, f"{key}: invalid related ID {other}"
            )
    return catalog, records


def check_history(records, base):
    require(re.fullmatch("[0-9a-f]{40}", base), "expected a full base commit")
    old = subprocess.check_output(
        ["git", "ls-tree", "-r", "--name-only", base, "--", str(FOLDER)],
        cwd=ROOT,
        text=True,
    )
    missing = {
        Path(p).stem for p in old.splitlines() if ID.fullmatch(Path(p).stem)
    } - records.keys()
    require(not missing, f"findings removed since base: {sorted(missing)}")


def check_cpu_tests(records):
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
            cwd=ROOT,
        )
    )
    packages = [p for p in metadata["packages"] if p["name"] == "m68k"]
    require(len(packages) == 1, "expected one locked m68k dependency")
    root = Path(packages[0]["manifest_path"]).resolve().parent
    for row in records.values():
        test = row.get("test", "")
        if test.startswith("m68k:"):
            check_link(root, test.removeprefix("m68k:"), test=True)


def ordered(records):
    return sorted(records.values(), key=lambda row: (row["priority"], row["id"]))


def render(records):
    lines = [
        "# Rumiga findings",
        "",
        "Generated by `python3 -IB scripts/findings.py render`. Select an ID for the record or a title for the evidence.",
        "",
        f"[Workflow and schema]({FOLDER}/README.md) · [Sources and reproductions]({FOLDER}/catalog.toml)",
        "",
        "Verified items are retained below. Reference disagreements remain visible even after a fix.",
        "An exploratory or external observation needs reproduction on the current board.",
        "",
    ]
    rows_by_priority = ordered(records)
    groups = [
        (
            title,
            [
                r
                for r in rows_by_priority
                if r["scope"] == scope and r["status"] != "verified"
            ],
        )
        for scope, title in SCOPES.items()
    ]
    groups.append(
        ("Verified", [r for r in rows_by_priority if r["status"] == "verified"])
    )
    for label, rows in groups:
        if not rows:
            continue
        verified = label == "Verified"
        column = "Scope" if verified else "Status"
        lines += [
            f"## {label} ({len(rows)})",
            "",
            f"| ID | Priority | {column} | Finding | Classification | Upstream |",
            "| --- | --- | --- | --- | --- | --- |",
        ]
        for row in rows:
            key = row["id"]
            value = SCOPES[row["scope"]] if verified else row["status"]
            title = row["title"].replace("|", r"\|")
            issues = " ".join(
                f"[{url.split('/')[4]}#{url.split('/')[-1]}]({url})"
                for url in row.get("issues", [])
            )
            evidence = row["evidence"]
            lines.append(
                f"| [{key}]({FOLDER}/{key}.toml) | {row['priority']} | {value} | [{title}]({evidence}) | {row['kind']} | {issues} |"
            )
        lines.append("")
    return "\n".join(lines)


def check_pr(body, records):
    declarations = [
        line.strip().removeprefix("Findings:").replace(",", " ").split()
        for line in body.splitlines()
        if line.strip().startswith("Findings:")
    ]
    require(len(declarations) <= 1, "use one Findings: line")
    ids = []
    if declarations and declarations[0] != ["none"]:
        ids = declarations[0]
        require(
            ids and len(ids) == len(set(ids)) and all(key in records for key in ids),
            "unknown, missing or duplicate finding ID",
        )
    if re.search(r"\b(DIFFERENT|UNOBSERVED)\b", body):
        require(
            ids,
            "declare Findings: <ID> for reported differences or missing measurements",
        )


def check_index(root, records):
    require(
        (root / INDEX).read_text(encoding="utf-8") == render(records),
        "stale FINDINGS.md, run the render command",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action", choices=("check", "render", "show"), nargs="?", default="check"
    )
    parser.add_argument("id", nargs="?")
    parser.add_argument("--base", help="reject removal of IDs from this Git commit")
    parser.add_argument(
        "--cpu-tests",
        action="store_true",
        help="check test names against the cached Cargo pin",
    )
    args = parser.parse_args()
    catalog, records = load(ROOT)
    path = ROOT / INDEX
    if args.action == "show":
        require(args.id in records, "supply an existing finding ID")
        record = records[args.id]
        print((ROOT / FOLDER / f"{args.id}.toml").read_text(encoding="utf-8"))
        print("Guide", catalog["probes"][record["probe"]]["guide"])
        print("Reproduce", catalog["probes"][record["probe"]]["command"])
        for ref in record["results"]:
            print(ref, catalog["references"][ref])
        return
    require(not args.id, "unexpected finding ID")
    if args.base:
        check_history(records, args.base)
    if args.cpu_tests:
        check_cpu_tests(records)
    check_pr(os.environ.get("PR_BODY", ""), records)
    if args.action == "render":
        path.write_text(render(records), encoding="utf-8")
    else:
        check_index(ROOT, records)
    print(f"Checked {len(records)} findings")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"findings: {error}")
