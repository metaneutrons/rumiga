// SPDX-License-Identifier: GPL-3.0-only
//! Reconstruct the m68k fork from published topic tips. Preview unless explicitly published.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};

use super::{capture_path, run_checked};

#[cfg(test)]
mod tests;

type Topics<'a> = &'a [(&'a str, Option<&'a str>)];
type Branches = BTreeMap<String, String>;

// Merge prerequisites before dependants. Every change has a topic of its own.
const TOPICS: Topics<'static> = &[
    ("feat/68000-stop-poll", None),
    ("feat/68000-branch-ipl", None),
    ("feat/68000-clr-long-ipl", None),
    ("feat/68000-move-long-ipl", None),
    ("feat/68000-subq-ipl", None),
    ("fix/68000-shift-tail", None),
    ("fix/68000-nested-irq", None),
    ("fork/portable-interpreter", None),
    ("fork/state-access", Some("fork/portable-interpreter")),
];

pub fn run(args: &[String]) -> Result<()> {
    let (path, publish) = match args {
        [repo] => (repo, false),
        [repo, flag] if flag == "--publish" => (repo, true),
        _ => bail!("usage: cargo xtask m68k-next <fork-directory> [--publish]"),
    };
    let repo = Repository::open(Path::new(path))?;
    let branches = repo.fetch()?;
    let master = repo.git(&["rev-parse", "refs/remotes/upstream/master"])?;
    let next = repo.build(&master, &branches, TOPICS)?;
    println!("master {master}\nnext   {next}");
    let cargo = executable("cargo")?;
    repo.with_candidate(&next, |path| test_profiles(&cargo, path))?;
    if publish {
        let previous = branches.get("next").map_or("", String::as_str);
        repo.publish(&master, &next, previous)?;
        println!("Published {next}");
    }
    Ok(())
}

// Resolve tools before entering a checkout. Keep the rustup proxy's filename.
fn executable(name: &str) -> Result<PathBuf> {
    let path = env::var_os("PATH").context("missing PATH")?;
    env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|file| file.is_file())
        .with_context(|| format!("no absolute PATH entry provides {name}"))
}

struct Repository {
    root: PathBuf,
    git_path: PathBuf,
}

impl Repository {
    fn open(root: &Path) -> Result<Self> {
        Ok(Self {
            root: root.canonicalize().context("missing fork directory")?,
            git_path: executable("git")?,
        })
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        capture_path(&self.root, &self.git_path, args)
    }

    fn command(&self, operation: &str) -> Command {
        let mut command = Command::new(&self.git_path);
        command
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .arg(operation);
        command
    }

    fn require_remote(&self, remote: &str, owner: &str, push: bool) -> Result<()> {
        let mut args = vec!["remote", "get-url", "--all"];
        if push {
            args.push("--push");
        }
        args.push(remote);
        let url = self.git(&args)?;
        let url = url.strip_suffix(".git").unwrap_or(&url);
        ensure!(
            url == format!("https://github.com/{owner}/m68k-rs")
                || url == format!("git@github.com:{owner}/m68k-rs"),
            "unexpected {remote} repository for {owner}"
        );
        Ok(())
    }

    fn fetch(&self) -> Result<Branches> {
        self.require_remote("upstream", "benletchford", false)?;
        self.require_remote("origin", "metaneutrons", false)?;
        self.require_remote("origin", "metaneutrons", true)?;
        self.git(&[
            "fetch",
            "--no-tags",
            "upstream",
            "master:refs/remotes/upstream/master",
        ])?;
        self.git(&[
            "fetch",
            "--prune",
            "--no-tags",
            "origin",
            "+refs/heads/*:refs/remotes/origin/*",
        ])?;
        let refs = self.git(&[
            "for-each-ref",
            "--format=%(refname:strip=3) %(objectname)",
            "refs/remotes/origin",
        ])?;
        refs.lines()
            .map(|line| {
                let (name, oid) = line.split_once(' ').context("invalid branch record")?;
                Ok((name.to_owned(), oid.to_owned()))
            })
            .collect()
    }

    fn ancestor(&self, older: &str, newer: &str) -> Result<bool> {
        let status = self
            .command("merge-base")
            .args(["--is-ancestor", older, newer])
            .status()?;
        match status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!("cannot determine branch ancestry"),
        }
    }

    fn check_history(&self, master: &str, previous: &str) -> Result<()> {
        let history = self.git(&[
            "log",
            "--first-parent",
            "--format=%P%x09%s",
            &format!("{master}..{previous}"),
        ])?;
        for line in history.lines() {
            let (parents, subject) = line.split_once('\t').context("missing merge subject")?;
            ensure!(
                parents.split_whitespace().count() == 2 && subject.starts_with("Merge branch '"),
                "unexpected commit on next. Preserve it on a topic branch first."
            );
        }
        Ok(())
    }

    fn build(&self, master: &str, branches: &Branches, topics: Topics<'_>) -> Result<String> {
        let origin = branches.get("master").context("missing fork master")?;
        ensure!(
            self.ancestor(origin, master)?,
            "fork master has diverged from upstream"
        );
        if let Some(previous) = branches.get("next") {
            self.check_history(master, previous)?;
        }
        let mut head = master.to_owned();
        for &(name, base) in topics {
            let tip = branches
                .get(name)
                .with_context(|| format!("missing published branch {name}"))?;
            self.check_topic(master, branches, name, base, tip)?;
            head = self.merge(&head, name, tip)?;
        }
        Ok(head)
    }

    fn check_topic(
        &self,
        master: &str,
        branches: &Branches,
        name: &str,
        base: Option<&str>,
        tip: &str,
    ) -> Result<()> {
        if let Some(base) = base {
            let prerequisite = branches
                .get(base)
                .with_context(|| format!("missing prerequisite {base}"))?;
            ensure!(
                self.ancestor(prerequisite, tip)?,
                "rebase {name} on the latest {base}"
            );
        }
        ensure!(
            !self.ancestor(tip, master)?,
            "{name} is already upstream. Retire it before rebuilding."
        );
        Ok(())
    }

    fn timestamp(&self, revision: &str) -> Result<u64> {
        self.git(&["show", "-s", "--format=%ct", revision])?
            .parse()
            .context("invalid commit time")
    }

    fn merge(&self, head: &str, name: &str, tip: &str) -> Result<String> {
        let tree = self
            .git(&["merge-tree", "--write-tree", head, tip])
            .with_context(|| format!("rebase {name} before rebuilding next"))?;
        let current = self.git(&["rev-parse", &format!("{head}^{{tree}}")])?;
        ensure!(
            tree != current,
            "{name} adds no changes. Check for an upstream squash or duplicate."
        );
        // Preserve the integration SHA when the parents and Git identity are unchanged.
        let stamp = self.timestamp(head)?.max(self.timestamp(tip)?);
        let date = format!("@{stamp} +0000");
        let output = self
            .command("commit-tree")
            .args([
                &tree,
                "-p",
                head,
                "-p",
                tip,
                "-m",
                &format!("Merge branch '{name}' into next"),
            ])
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()?;
        ensure!(
            output.status.success(),
            "commit-tree failed for {name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    }

    fn with_candidate(&self, next: &str, check: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("candidate");
        run_checked(
            self.command("worktree")
                .args(["add", "--detach"])
                .arg(&path)
                .arg(next),
            "create candidate worktree",
        )?;
        let tests = check(&path);
        run_checked(
            self.command("worktree").arg("remove").arg(&path),
            "remove candidate worktree",
        )?;
        tests
    }

    fn publish(&self, master: &str, next: &str, previous: &str) -> Result<()> {
        self.require_remote("origin", "metaneutrons", true)?;
        // Keep old pins fetchable even after replacing the integration branch.
        self.git(&[
            "push",
            "--atomic",
            &format!("--force-with-lease=refs/heads/next:{previous}"),
            "origin",
            &format!("{master}:refs/heads/master"),
            &format!("{next}:refs/heads/next"),
            &format!("{next}:refs/tags/rumiga/{next}"),
        ])?;
        Ok(())
    }
}

fn test_profiles(cargo: &Path, path: &Path) -> Result<()> {
    for profile in [&[][..], &["--no-default-features", "--features", "no_std"]] {
        let mut command = Command::new(cargo);
        command
            .current_dir(path)
            .stdin(Stdio::null())
            .env_remove("RUSTUP_TOOLCHAIN")
            .args(["test", "--locked", "--quiet"])
            .args(profile);
        run_checked(&mut command, "m68k candidate tests")?;
    }
    Ok(())
}
