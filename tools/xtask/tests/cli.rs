//! Exercise the real command boundary without credentials or network access.
use std::process::Command;

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rumiga-xtask"));
    for key in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GITHUB_EVENT_NAME",
        "GITHUB_EVENT_PATH",
        "GITHUB_OUTPUT",
        "GITHUB_STEP_SUMMARY",
        "PR_BODY",
    ] {
        command.env_remove(key);
    }
    command
}

#[test]
fn register_and_reproduction_command_are_readable_from_a_subdirectory() {
    let result = cli()
        .args(["findings", "show", "PAULA-001"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report = String::from_utf8(result.stdout).unwrap();
    assert!(report.contains("PAULA-001") && report.contains("Reproduce cargo"));
    let bad = cli()
        .args(["findings", "show", "NOT-A-CASE"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let check = cli().args(["findings", "check"]).output().unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[cfg(unix)]
#[test]
fn policy_reports_the_workspace_floor_and_fails_closed_on_missing_pr_inputs() {
    let output = tempfile::NamedTempFile::new().unwrap();
    let mut command = cli();
    command
        .arg("policy")
        .env("GITHUB_OUTPUT", output.path())
        .env("GITHUB_EVENT_NAME", "pull_request")
        .env_remove("BASE");
    assert_eq!(command.output().unwrap().status.code(), Some(2));
    let report = command
        .env("BASE", "HEAD")
        .env("PR_HEAD", "HEAD")
        .env("PR_TITLE", "docs: verify policy")
        .env("PR_BODY", "")
        .output()
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let msrv = env!("CARGO_PKG_RUST_VERSION");
    assert_eq!(
        std::fs::read_to_string(output.path()).unwrap(),
        format!("docs=false\nmsrv={msrv}\n")
    );
}

#[cfg(unix)]
#[test]
fn trusted_checker_reports_pending_and_terminal_states_to_a_local_gh_double() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let sandbox = tempfile::tempdir().unwrap();
    let gh = sandbox.path().join("gh");
    let summary = sandbox.path().join("summary");
    let log = sandbox.path().join("states");
    let event = sandbox.path().join("comment");
    // PATH contains only this executable. No real GitHub request can be issued.
    fs::write(&gh,r#"#!/bin/sh
set -eu
test "$1" = api
case "$2" in
  repos/test/project/pulls/7)
    echo '{"state":"open","user":{"login":"metaneutrons","type":"User"},"commits":1,"head":{"sha":"a1","repo":{"id":2}},"base":{"ref":"main","repo":{"id":1}}}'
    ;;
  repos/test/project/pulls/7/commits*)
    case "$MODE" in
      invalid) echo broken ;;
      unavailable) exit 3 ;;
      *) echo '[[{"sha":"a1","author":{"login":"metaneutrons","type":"User"},"commit":{"message":"fix: own change","author":{"email":"owner@example.org"}}}]]' ;;
    esac
    ;;
  repos/test/project/pulls\?*)
    if test "$MODE" = duplicate; then
      echo '[[{"number":7,"head":{"sha":"a1"}},{"number":8,"head":{"sha":"a1"}}]]'
    else
      echo '[[{"number":7,"head":{"sha":"a1"}}]]'
    fi
    ;;
  repos/test/project/statuses/a1)
    test "$4" = POST
    echo "$6" >> "$STATES"
    echo '{}'
    ;;
  *) exit 5 ;;
esac
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&event, r#"{"action":"created"}"#).unwrap();
    let mut command = cli();
    command
        .env_clear()
        .env("PATH", sandbox.path())
        .env("GITHUB_EVENT_NAME", "issue_comment")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_RUN_ID", "42")
        .env("GITHUB_STEP_SUMMARY", &summary)
        .env("STATES", &log)
        .args(["cla", "test/project", "7"]);
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", profile);
    }
    for (mode, state) in [
        ("owner", "success"),
        ("duplicate", "failure"),
        ("unavailable", "error"),
        ("invalid", "error"),
    ] {
        fs::write(&log, "").unwrap();
        let reply = command.env("MODE", mode).output().unwrap();
        assert_eq!(
            reply.status.success(),
            mode == "owner",
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            format!("state=pending\nstate={state}\n")
        );
    }
    assert!(
        fs::read_to_string(&summary)
            .unwrap()
            .contains("Owner exempt")
    );
    fs::write(&event, "invalid").unwrap();
    assert_eq!(command.output().unwrap().status.code(), Some(2));
}
