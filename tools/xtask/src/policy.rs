//! Workspace, commit-message and pull-request policy checks.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::NamedTempFile;
use toml::Value;

fn require(condition: bool, reason: impl Into<String>) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(reason.into())
    }
}

fn read_toml(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    toml::from_str(&text).map_err(|error| error.to_string())
}

fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let result = command.output().map_err(|error| error.to_string())?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        Err(String::from_utf8_lossy(&result.stderr)
            .trim_end()
            .to_owned())
    }
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let value: Vec<char> = value.chars().collect();
    let mut matched = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    matched[0][0] = true;
    for (pattern_index, character) in pattern.iter().enumerate() {
        if *character == '*' && matched[pattern_index][0] {
            matched[pattern_index + 1][0] = true;
        }
        for value_index in 0..value.len() {
            if !matched[pattern_index][value_index] {
                continue;
            }
            match character {
                '*' => {
                    matched[pattern_index + 1][value_index] = true;
                    matched[pattern_index + 1][value_index + 1] = true;
                }
                '?' => matched[pattern_index + 1][value_index + 1] = true,
                exact if *exact == value[value_index] => {
                    matched[pattern_index + 1][value_index + 1] = true;
                }
                _ => {}
            }
        }
        if *character == '*' {
            for value_index in 1..=value.len() {
                if matched[pattern_index + 1][value_index - 1] {
                    matched[pattern_index + 1][value_index] = true;
                }
            }
        }
    }
    matched[pattern.len()][value.len()]
}

fn expand_workspace_pattern(root: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![root.to_path_buf()];
    for segment in pattern.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        let mut next = Vec::new();
        for path in &paths {
            if segment.contains(['*', '?']) {
                let entries = match fs::read_dir(path) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.to_string()),
                };
                for entry in entries {
                    let entry = entry.map_err(|error| error.to_string())?;
                    let name = entry.file_name();
                    if name
                        .to_str()
                        .is_some_and(|name| wildcard_match(segment, name))
                    {
                        next.push(entry.path());
                    }
                }
            } else {
                let candidate = path.join(segment);
                if candidate.exists() {
                    next.push(candidate);
                }
            }
        }
        paths = next;
    }
    Ok(paths)
}

fn check_workspace(root: &Path) -> Result<String, String> {
    let workspace = read_toml(&root.join("Cargo.toml"))?;
    let toolchain = read_toml(&root.join("rust-toolchain.toml"))?;
    let members = workspace
        .get("workspace")
        .and_then(|value| value.get("members"))
        .and_then(Value::as_array)
        .ok_or_else(|| "workspace.members must be an array".to_owned())?;
    let package = workspace
        .get("workspace")
        .and_then(|value| value.get("package"))
        .ok_or_else(|| "workspace.package is missing".to_owned())?;
    let msrv = package
        .get("rust-version")
        .and_then(Value::as_str)
        .ok_or_else(|| "workspace.package.rust-version is missing".to_owned())?;
    let channel = toolchain
        .get("toolchain")
        .and_then(|value| value.get("channel"))
        .and_then(Value::as_str)
        .ok_or_else(|| "toolchain.channel is missing".to_owned())?;
    let components: Vec<_> = channel.split('.').collect();
    require(
        components.len() == 3,
        "stable Rust pin must have three components",
    )?;
    let major = components[0]
        .parse::<u64>()
        .map_err(|_| "stable Rust pin must be numeric".to_owned())?;
    let minor = components[1]
        .parse::<i64>()
        .map_err(|_| "stable Rust pin must be numeric".to_owned())?;
    let _patch = components[2]
        .parse::<u64>()
        .map_err(|_| "stable Rust pin must be numeric".to_owned())?;
    require(
        msrv == format!("{major}.{}.0", minor - 4),
        "MSRV must be stable minus four minors",
    )?;
    for pattern in members {
        let pattern = pattern
            .as_str()
            .ok_or_else(|| "workspace member glob must be a string".to_owned())?;
        for folder in expand_workspace_pattern(root, pattern)? {
            let path = folder.join("Cargo.toml");
            let member = read_toml(&path).map_err(|_| path.display().to_string())?;
            let rust_version = member
                .get("package")
                .and_then(|value| value.get("rust-version"));
            let lints = member.get("lints");
            require(
                rust_version
                    == Some(&Value::Table(toml::map::Map::from_iter([(
                        "workspace".to_owned(),
                        Value::Boolean(true),
                    )]))),
                path.display().to_string(),
            )?;
            require(
                lints
                    == Some(&Value::Table(toml::map::Map::from_iter([(
                        "workspace".to_owned(),
                        Value::Boolean(true),
                    )]))),
                path.display().to_string(),
            )?;
        }
    }
    Ok(msrv.to_owned())
}

fn docs_only(paths: &[&[u8]]) -> bool {
    !paths.is_empty()
        && paths.iter().all(|path| {
            path.ends_with(b".md") && (!path.contains(&b'/') || path.starts_with(b"specs/"))
        })
}

fn message_ok(root: &Path, body: &[u8]) -> Result<bool, String> {
    let mut file = NamedTempFile::new().map_err(|error| error.to_string())?;
    file.write_all(body).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())?;
    let status = Command::new("sh")
        .current_dir(root)
        .arg("scripts/hooks/check-commit-message.sh")
        .arg(file.path())
        .stderr(std::process::Stdio::piped())
        .status()
        .map_err(|error| error.to_string())?;
    Ok(status.success())
}

fn check_pull_request(
    root: &Path,
    base: &str,
    head: &str,
    title: &str,
    body: &str,
) -> Result<bool, String> {
    let message = format!("{title}\n\n{body}");
    require(
        message_ok(root, message.as_bytes())?,
        "Invalid PR title or attribution",
    )?;
    let revisions = output(
        Command::new("git")
            .current_dir(root)
            .args(["rev-list", &format!("{base}..{head}")]),
    )?;
    let revisions = String::from_utf8(revisions).map_err(|error| error.to_string())?;
    for revision in revisions.lines() {
        let message = output(Command::new("git").current_dir(root).args([
            "show",
            "-s",
            "--format=%B",
            revision,
        ]))?;
        require(
            message_ok(root, &message)?,
            format!("Invalid commit message in {revision}"),
        )?;
    }
    let diff = output(Command::new("git").current_dir(root).args([
        "diff",
        "--no-renames",
        "--name-only",
        "-z",
        base,
        "HEAD",
        "--",
    ]))?;
    let trimmed = diff.strip_suffix(&[0]).unwrap_or(&diff);
    let paths: Vec<_> = trimmed.split(|byte| *byte == 0).collect();
    Ok(docs_only(&paths))
}

fn run_checks(root: &Path) -> Result<String, String> {
    require(
        docs_only(&[b"README.md", b"specs/a.md"]),
        "Docs classifier positive",
    )?;
    for paths in [
        Vec::<&[u8]>::new(),
        vec![b"Cargo.lock"],
        vec![b"README.md", b"src/lib.rs"],
        vec![b"src/a.md"],
    ] {
        require(!docs_only(&paths), "Docs classifier negative")?;
    }
    require(
        message_ok(root, b"feat(board): support overlays")?,
        "Commit hook positive",
    )?;
    require(
        !message_ok(root, b"untyped change")?,
        "Commit hook negative",
    )?;
    require(
        !message_ok(root, b"fix: timing\n\nCo-authored-by: Codex")?,
        "Trailer negative",
    )?;
    check_workspace(root)
}

fn write_output(path: &Path, docs: bool, msrv: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    writeln!(file, "docs={docs}\nmsrv={msrv}").map_err(|error| error.to_string())
}

pub fn run(args: &[String]) -> Result<(), String> {
    require(args.is_empty(), "cargo xtask policy takes no arguments")?;
    let root = env::current_dir().map_err(|error| error.to_string())?;
    let msrv = run_checks(&root)?;
    let docs = if env::var("GITHUB_EVENT_NAME").as_deref() == Ok("pull_request") {
        let required = |key: &str| env::var(key).map_err(|error| error.to_string());
        check_pull_request(
            &root,
            &required("BASE")?,
            &required("PR_HEAD")?,
            &required("PR_TITLE")?,
            &required("PR_BODY")?,
        )?
    } else {
        false
    };
    let values = format!("docs={docs}\nmsrv={msrv}");
    if let Some(output_path) = env::var_os("GITHUB_OUTPUT") {
        write_output(Path::new(&output_path), docs, &msrv)?;
    } else {
        println!("{values}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, text).expect("write fixture");
    }

    fn command(root: &Path, args: &[&str]) -> Vec<u8> {
        output(Command::new(args[0]).current_dir(root).args(&args[1..])).expect("command succeeds")
    }

    fn fixture_workspace() -> tempfile::TempDir {
        let temp = tempfile::tempdir().expect("temporary root");
        let root = temp.path();
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/rumiga-*\", \"tools/conformance\", \"tools/xtask\"]\n[workspace.package]\nrust-version = \"1.97.0\"\n",
        );
        write(
            &root.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.101.2\"\n",
        );
        for name in [
            "crates/rumiga-core",
            "crates/rumiga-cpu",
            "tools/conformance",
            "tools/xtask",
        ] {
            write(
                &root.join(name).join("Cargo.toml"),
                "[package]\nrust-version.workspace = true\n[lints]\nworkspace = true\n",
            );
        }
        temp
    }

    #[test]
    fn docs_classifier_matches_every_scripted_control() {
        assert!(docs_only(&[b"README.md", b"specs/a.md"]));
        assert!(!docs_only(&[]));
        assert!(!docs_only(&[b"Cargo.lock"]));
        assert!(!docs_only(&[b"README.md", b"src/lib.rs"]));
        assert!(!docs_only(&[b"src/a.md"]));
        assert!(docs_only(&[b"specs/feature/deep.md"]));
    }

    #[test]
    fn glob_match_and_workspace_contract_have_positive_and_negative_controls() {
        assert!(wildcard_match("rumiga-*", "rumiga-core"));
        assert!(wildcard_match("file?.md", "file1.md"));
        assert!(!wildcard_match("rumiga-*", "signals"));
        let temp = fixture_workspace();
        assert_eq!(
            check_workspace(temp.path()).expect("valid workspace"),
            "1.97.0"
        );
        write(
            &temp.path().join("crates/rumiga-core/Cargo.toml"),
            "[package]\nrust-version = \"1.97.0\"\n[lints]\nworkspace = true\n",
        );
        assert!(check_workspace(temp.path()).is_err());
        write(
            &temp.path().join("crates/rumiga-core/Cargo.toml"),
            "[package]\nrust-version.workspace = true\n[lints]\nworkspace = true\n",
        );
        write(
            &temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/rumiga-*\"]\n[workspace.package]\nrust-version = \"1.96.0\"\n",
        );
        assert!(
            check_workspace(temp.path())
                .expect_err("MSRV should follow pin")
                .contains("stable minus four")
        );
        write(
            &temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/rumiga-*\"]\n[workspace.package]\nrust-version = \"1.97.0\"\n",
        );
        write(
            &temp.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"nightly\"\n",
        );
        assert!(check_workspace(temp.path()).is_err());
    }

    #[test]
    fn commit_hook_accepts_conventional_and_rejects_bad_attribution() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(message_ok(&root, b"feat(board): support overlays").expect("hook"));
        assert!(!message_ok(&root, b"untyped change").expect("hook"));
        assert!(!message_ok(&root, b"fix: timing\n\nCo-authored-by: Codex").expect("hook"));
        let temp = tempfile::tempdir().expect("hostile-message root");
        let injected = temp.path().join("executed");
        let hostile = format!("docs: review\n\n$(touch {})", injected.display());
        assert!(message_ok(&root, hostile.as_bytes()).expect("body is plain text"));
        assert!(!injected.exists());
    }

    #[test]
    fn pull_request_gate_checks_pr_title_commits_and_diff_scope() {
        let temp = tempfile::tempdir().expect("repository");
        let root = temp.path();
        let project_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let hook = root.join("scripts/hooks/check-commit-message.sh");
        fs::create_dir_all(hook.parent().expect("hook directory")).expect("hook parent");
        fs::copy(
            project_root.join("scripts/hooks/check-commit-message.sh"),
            &hook,
        )
        .expect("copy commit hook");
        command(root, &["git", "init", "-q"]);
        command(root, &["git", "config", "user.name", "Policy test"]);
        command(
            root,
            &["git", "config", "user.email", "policy@example.test"],
        );
        write(&root.join("README.md"), "base\n");
        command(root, &["git", "add", "."]);
        command(root, &["git", "commit", "-qm", "docs: seed repository"]);
        let base =
            String::from_utf8(command(root, &["git", "rev-parse", "HEAD"])).expect("base text");
        write(&root.join("README.md"), "updated\n");
        command(root, &["git", "add", "."]);
        command(root, &["git", "commit", "-qm", "docs: update README"]);
        let head =
            String::from_utf8(command(root, &["git", "rev-parse", "HEAD"])).expect("head text");
        assert!(
            check_pull_request(
                root,
                base.trim(),
                head.trim(),
                "docs: update instructions",
                "Update README"
            )
            .expect("valid docs PR")
        );
        assert!(
            check_pull_request(
                root,
                base.trim(),
                head.trim(),
                "untyped change",
                "Update README"
            )
            .expect_err("invalid title")
            .contains("Invalid PR title")
        );
        write(&root.join("src/lib.rs"), "pub fn changed() {}\n");
        command(root, &["git", "add", "."]);
        command(root, &["git", "commit", "-qm", "feat: add source"]);
        let new_head =
            String::from_utf8(command(root, &["git", "rev-parse", "HEAD"])).expect("new head");
        assert!(
            !check_pull_request(
                root,
                base.trim(),
                new_head.trim(),
                "feat: add source",
                "Add source"
            )
            .expect("valid code PR")
        );
    }

    #[test]
    fn policy_runs_gates_and_output_is_appended_in_expected_format() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let msrv = run_checks(&root).expect("repository gates");
        assert_eq!(msrv, "1.97.0");
        assert!(run(&["unexpected".to_owned()]).is_err());
        let temp = tempfile::tempdir().expect("output directory");
        let path = temp.path().join("output");
        write_output(&path, true, &msrv).expect("append output");
        write_output(&path, false, &msrv).expect("append second output");
        assert_eq!(
            fs::read_to_string(path).expect("output contents"),
            "docs=true\nmsrv=1.97.0\ndocs=false\nmsrv=1.97.0\n"
        );
    }
}
