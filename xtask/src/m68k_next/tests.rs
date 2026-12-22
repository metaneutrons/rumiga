// SPDX-License-Identifier: GPL-3.0-only

use super::{Branches, Repository, Topics};
use anyhow::Result;
use tempfile::TempDir;

const TOPICS: Topics<'static> = &[("fix", None), ("feature", Some("fix"))];

struct Fixture {
    _temp: TempDir,
    repo: Repository,
    branches: Branches,
}

fn commit(repo: &Repository, value: &str, parent: Option<&str>) -> Result<String> {
    std::fs::write(repo.root.join("file"), value)?;
    repo.git(&["add", "file"])?;
    let tree = repo.git(&["write-tree"])?;
    parent.map_or_else(
        || repo.git(&["commit-tree", &tree, "-m", value]),
        |id| repo.git(&["commit-tree", &tree, "-p", id, "-m", value]),
    )
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix("fork with spaces ")
            .tempdir()?;
        let repo = Repository::open(temp.path())?;
        repo.git(&["init", "-q"])?;
        repo.git(&["config", "user.name", "Integration test"])?;
        repo.git(&["config", "user.email", "test@example.invalid"])?;
        let base = commit(&repo, "base", None)?;
        let first = commit(&repo, "fix", Some(&base))?;
        let second = commit(&repo, "feature", Some(&first))?;
        let branches = Branches::from([
            ("master".into(), base),
            ("fix".into(), first),
            ("feature".into(), second),
        ]);
        Ok(Self {
            _temp: temp,
            repo,
            branches,
        })
    }

    fn build(&self) -> Result<String> {
        self.repo
            .build(&self.branches["master"], &self.branches, TOPICS)
    }
}

#[test]
fn repeatable_merge_only_history() -> Result<()> {
    let mut f = Fixture::new()?;
    let result = f.build()?;
    f.branches.insert("next".into(), result.clone());
    assert_eq!(f.build()?, result);
    assert_eq!(f.repo.git(&["show", &format!("{result}:file")])?, "feature");
    let range = format!("{}..{result}", f.branches["master"]);
    let commits = f
        .repo
        .git(&["log", "--first-parent", "--format=%P", &range])?;
    let tips: Vec<_> = commits
        .lines()
        .filter_map(|line| line.split_once(' ').map(|(_, tip)| tip))
        .collect();
    assert_eq!(
        tips,
        [f.branches["feature"].as_str(), f.branches["fix"].as_str()]
    );
    Ok(())
}

#[test]
fn refuse_direct_commit_on_next() -> Result<()> {
    let mut f = Fixture::new()?;
    let direct = commit(&f.repo, "unique", Some(&f.branches["master"]))?;
    f.branches.insert("next".into(), direct);
    assert!(
        f.build()
            .unwrap_err()
            .to_string()
            .contains("unexpected commit")
    );
    Ok(())
}

#[test]
fn refuse_stale_dependent_branch() -> Result<()> {
    let mut f = Fixture::new()?;
    let stale = commit(&f.repo, "stale", Some(&f.branches["master"]))?;
    f.branches.insert("feature".into(), stale);
    assert!(
        f.build()
            .unwrap_err()
            .to_string()
            .contains("rebase feature")
    );
    Ok(())
}

#[test]
fn refuse_missing_or_merged_fix() -> Result<()> {
    let mut f = Fixture::new()?;
    let result = f.repo.build(&f.branches["fix"], &f.branches, TOPICS);
    assert!(result.unwrap_err().to_string().contains("already upstream"));
    f.branches.remove("fix");
    assert!(
        f.build()
            .unwrap_err()
            .to_string()
            .contains("missing published branch")
    );
    Ok(())
}

#[test]
fn refuse_conflict_and_squash() -> Result<()> {
    let f = Fixture::new()?;
    let other = commit(&f.repo, "other", Some(&f.branches["master"]))?;
    let result = f.repo.build(&other, &f.branches, TOPICS);
    assert!(result.unwrap_err().to_string().contains("rebase fix"));
    let squash = commit(&f.repo, "fix", Some(&other))?;
    let result = f.repo.build(&squash, &f.branches, TOPICS);
    assert!(result.unwrap_err().to_string().contains("adds no changes"));
    Ok(())
}

#[test]
fn reject_unexpected_or_extra_push_destinations() -> Result<()> {
    let f = Fixture::new()?;
    let url = "https://github.com/metaneutrons/m68k-rs.git";
    f.repo.git(&["remote", "add", "origin", url])?;
    f.repo.require_remote("origin", "metaneutrons", false)?;
    f.repo.require_remote("origin", "metaneutrons", true)?;
    f.repo
        .git(&["remote", "set-url", "--add", "--push", "origin", url])?;
    f.repo.git(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        "https://example.invalid/other.git",
    ])?;
    assert!(
        f.repo
            .require_remote("origin", "metaneutrons", true)
            .is_err()
    );
    Ok(())
}

#[test]
fn cleanup_after_failed_candidate_tests() -> Result<()> {
    let f = Fixture::new()?;
    let before = f.repo.git(&["worktree", "list", "--porcelain"])?;
    let failure = f.repo.with_candidate(&f.branches["master"], |path| {
        assert!(path.join("file").exists());
        anyhow::bail!("candidate tests failed")
    });
    assert_eq!(failure.unwrap_err().to_string(), "candidate tests failed");
    assert_eq!(before, f.repo.git(&["worktree", "list", "--porcelain"])?);
    Ok(())
}
