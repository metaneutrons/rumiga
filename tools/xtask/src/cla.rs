//! Contribution licence checks used by the pull-request status workflow.
//!
//! The policy lives here so the workflow can execute a locked Rust binary. All
//! GitHub access goes through `gh api`, which also keeps this command usable
//! with the permissions already granted to the workflow token.

use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

const CONTEXT: &str = "contribution-licence/v1";
const HISTORICAL_BASELINE: &str = "";
const DECLARATION: &str = "I accept CONTRIBUTION-LICENSE v1 and license my contribution to this pull request to everyone under Apache-2.0.";
const OWNER: &str = "metaneutrons";
const HISTORICAL_GRANT: &str = "To the extent that I own or am authorised to license the relevant rights, I also license my earlier contributions identified by the following commits to everyone under Apache-2.0, in addition to the licences previously granted.";
const PREVIOUS_GRANT: &str = "Previous historical grant: ";
const PROJECT_BOTS: [&str; 1] = ["dependabot[bot]"];

const AUTHOR_QUERY: &str = r"
query ($owner: String!, $repo: String!, $sha: String!) {
  repository(owner: $owner, name: $repo) {
    object(expression: $sha) {
      ... on Commit {
        authors(first: 100) {
          totalCount
          nodes { email user { login } }
        }
      }
    }
  }
}
";

const HISTORY_QUERY: &str = r"
query ($owner: String!, $repo: String!, $sha: String!, $cursor: String) {
  repository(owner: $owner, name: $repo) {
    object(expression: $sha) {
      ... on Commit {
        history(first: 50, after: $cursor) {
          pageInfo { endCursor hasNextPage }
          nodes {
            oid
            authors(first: 100) { totalCount nodes { user { login } } }
          }
        }
      }
    }
  }
}
";

trait Api {
    fn call(&mut self, args: &[String]) -> Result<Value, String>;
}

struct GhApi;

impl Api for GhApi {
    fn call(&mut self, args: &[String]) -> Result<Value, String> {
        let output = Command::new("gh")
            .arg("api")
            .args(args)
            .output()
            .map_err(|error| format!("could not execute gh api: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "gh api failed with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("gh api returned invalid JSON: {error}"))
    }
}

fn api<A: Api>(api: &mut A, args: &[String]) -> Result<Value, String> {
    api.call(args)
}

fn api_args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn pages<A: Api>(client: &mut A, path: &str) -> Result<Vec<Value>, String> {
    let response = api(
        client,
        &[
            path.to_owned(),
            "--paginate".to_owned(),
            "--slurp".to_owned(),
        ],
    )?;
    let pages = response
        .as_array()
        .ok_or_else(|| "GitHub pagination response was not an array".to_owned())?;
    let mut items = Vec::new();
    for page in pages {
        let page = page
            .as_array()
            .ok_or_else(|| "GitHub pagination page was not an array".to_owned())?;
        items.extend(page.iter().cloned());
    }
    Ok(items)
}

fn login(user: Option<&Value>) -> String {
    user.and_then(|value| value.get("login"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase()
}

fn string_field<'a>(value: &'a Value, field: &str, context: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("GitHub response is missing {context}.{field}"))
}

fn array_field<'a>(value: &'a Value, field: &str, context: &str) -> Result<&'a [Value], String> {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("GitHub response is missing {context}.{field}"))
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn exempt(user: Option<&Value>, pr: &Value) -> Result<bool, String> {
    let account = login(user);
    if account == OWNER {
        return Ok(true);
    }
    let head_repo = pr
        .get("head")
        .and_then(|head| head.get("repo"))
        .filter(|repo| !repo.is_null());
    let base_repo = pr
        .get("base")
        .and_then(|base| base.get("repo"))
        .ok_or_else(|| "GitHub pull request is missing base.repo".to_owned())?;
    if head_repo.and_then(|repo| repo.get("id")) != base_repo.get("id") {
        return Ok(false);
    }
    let opener = login(pr.get("user"));
    if opener != OWNER && !PROJECT_BOTS.contains(&opener.as_str()) {
        return Ok(false);
    }
    Ok(user
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str)
        == Some("Bot")
        && PROJECT_BOTS.contains(&account.as_str()))
}

fn normalized_body(body: &str) -> String {
    body.replace("\r\n", "\n").trim().to_owned()
}

fn comment_body(comment: &Value) -> Result<Option<String>, String> {
    let user = comment.get("user").filter(|value| !value.is_null());
    let created = comment.get("created_at").and_then(Value::as_str);
    let updated = comment.get("updated_at").and_then(Value::as_str);
    let is_user = user
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str)
        == Some("User");
    if !is_user || created.is_none() || created != updated {
        return Ok(None);
    }
    let body = string_field(comment, "body", "comment")?;
    Ok(Some(normalized_body(body)))
}

fn acceptance_logins(comments: &[Value]) -> Result<HashSet<String>, String> {
    let mut accepted = HashSet::new();
    for comment in comments {
        if comment_body(comment)?.as_deref() == Some(DECLARATION) {
            accepted.insert(login(comment.get("user")));
        }
    }
    Ok(accepted)
}

fn identity_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"\A([^<>\n]+?)\s*<([^<>\s]+)>\z").expect("valid identity regex")
    })
}

fn trailer_line_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"\A[A-Za-z0-9-]+:").expect("valid trailer regex"))
}

fn trailers(message: &str) -> Result<Vec<(String, String)>, String> {
    let trimmed = message.trim_end();
    let parts: Vec<&str> = Regex::new(r"\n[ \t]*\n")
        .expect("valid paragraph regex")
        .split(trimmed)
        .collect();
    if parts.len() < 2 {
        return Ok(Vec::new());
    }
    let lines: Vec<&str> = parts[parts.len() - 1].lines().collect();
    if !lines.iter().all(|line| trailer_line_regex().is_match(line)) {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.to_lowercase();
        if key != "signed-off-by" && key != "co-authored-by" {
            continue;
        }
        let value = value.trim();
        let captures = identity_regex()
            .captures(value)
            .ok_or_else(|| format!("Malformed {} trailer", line.split_once(':').unwrap().0))?;
        found.push((key, captures[2].to_lowercase()));
    }
    Ok(found)
}

fn repo_parts(repo: &str) -> Result<(&str, &str), String> {
    let mut parts = repo.split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return Err(format!("expected OWNER/REPO, received {repo}"));
    }
    Ok((owner, name))
}

fn coauthor_logins<A: Api>(
    client: &mut A,
    repo: &str,
    sha: &str,
) -> Result<HashMap<String, String>, String> {
    let (owner, name) = repo_parts(repo)?;
    let response = api(
        client,
        &[
            "graphql".to_owned(),
            "-f".to_owned(),
            format!("query={AUTHOR_QUERY}"),
            "-f".to_owned(),
            format!("owner={owner}"),
            "-f".to_owned(),
            format!("repo={name}"),
            "-f".to_owned(),
            format!("sha={sha}"),
        ],
    )?;
    let authors = response
        .pointer("/data/repository/object/authors")
        .ok_or_else(|| "GitHub did not return commit authors".to_owned())?;
    let nodes = array_field(authors, "nodes", "authors")?;
    let total = authors
        .get("totalCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| "GitHub did not return the co-author count".to_owned())?;
    if total != nodes.len() as u64 {
        return Err("GitHub did not return every co-author".to_owned());
    }
    let mut accounts = HashMap::new();
    for author in nodes.iter().skip(1) {
        let email = string_field(author, "email", "author")?.to_lowercase();
        accounts.insert(email, login(author.get("user")));
    }
    Ok(accounts)
}

fn historical_declaration(repo: &str, shas: &[String]) -> String {
    let commits = shas
        .iter()
        .map(|sha| format!("- https://github.com/{repo}/commit/{sha}"))
        .collect::<Vec<_>>()
        .join("\n");
    [DECLARATION, HISTORICAL_GRANT, &commits].join("\n\n")
}

fn history_for<A: Api>(
    client: &mut A,
    repo: &str,
    accounts: &HashSet<String>,
    baseline: &str,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut result: HashMap<String, Vec<String>> = accounts
        .iter()
        .cloned()
        .map(|account| (account, Vec::new()))
        .collect();
    if accounts.is_empty() || baseline.is_empty() {
        return Ok(result);
    }
    let (owner, name) = repo_parts(repo)?;
    let mut cursor: Option<String> = None;
    loop {
        let mut args = vec![
            "graphql".to_owned(),
            "-f".to_owned(),
            format!("query={HISTORY_QUERY}"),
            "-f".to_owned(),
            format!("owner={owner}"),
            "-f".to_owned(),
            format!("repo={name}"),
            "-f".to_owned(),
            format!("sha={baseline}"),
        ];
        if let Some(cursor) = &cursor {
            args.extend(["-f".to_owned(), format!("cursor={cursor}")]);
        }
        let response = api(client, &args)?;
        let page = response
            .pointer("/data/repository/object/history")
            .ok_or_else(|| "GitHub did not return historical commits".to_owned())?;
        let commits = array_field(page, "nodes", "history")?;
        for commit in commits {
            let sha = string_field(commit, "oid", "historical commit")?.to_owned();
            let authors = commit
                .get("authors")
                .ok_or_else(|| "GitHub did not return historical authors".to_owned())?;
            let nodes = array_field(authors, "nodes", "historical authors")?;
            let total = authors
                .get("totalCount")
                .and_then(Value::as_u64)
                .ok_or_else(|| "GitHub did not return the historical author count".to_owned())?;
            if total != nodes.len() as u64 {
                return Err("GitHub did not return every historical author".to_owned());
            }
            for author in nodes {
                let account = login(author.get("user"));
                if let Some(shas) = result.get_mut(&account) {
                    shas.push(sha.clone());
                }
            }
        }
        let page_info = page
            .get("pageInfo")
            .ok_or_else(|| "GitHub did not return history pagination data".to_owned())?;
        let has_next = page_info
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or_else(|| "GitHub did not return history pagination data".to_owned())?;
        if !has_next {
            break;
        }
        let next = page_info
            .get("endCursor")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "GitHub did not return the next history page".to_owned())?;
        if cursor.as_deref() == Some(next) {
            return Err("GitHub did not return the next history page".to_owned());
        }
        cursor = Some(next.to_owned());
    }
    for shas in result.values_mut() {
        shas.sort();
        shas.dedup();
    }
    Ok(result)
}

fn positive_number(value: &str) -> bool {
    !value.is_empty()
        && value != "0"
        && !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn verified_previous_grant<A: Api>(
    client: &mut A,
    repo: &str,
    number: u64,
    account: &str,
    body: &str,
    expected: &str,
) -> Result<bool, String> {
    let prefix = format!("{DECLARATION}\n\n{PREVIOUS_GRANT}");
    let Some(url) = body.strip_prefix(&prefix) else {
        return Ok(false);
    };
    let expected_prefix = format!("https://github.com/{repo}/pull/");
    let Some(pull_fragment) = url.strip_prefix(&expected_prefix) else {
        return Ok(false);
    };
    let Some((pull_number, comment_part)) = pull_fragment.split_once("#issuecomment-") else {
        return Ok(false);
    };
    if !positive_number(pull_number) || !positive_number(comment_part) {
        return Ok(false);
    }
    let Ok(source_number) = pull_number.parse::<u64>() else {
        return Ok(false);
    };
    if source_number == number {
        return Ok(false);
    }
    let source = api(
        client,
        &api_args(&[&format!("repos/{repo}/issues/comments/{comment_part}")]),
    )?;
    if source.get("issue_url").and_then(Value::as_str)
        != Some(format!("https://api.github.com/repos/{repo}/issues/{source_number}").as_str())
    {
        return Ok(false);
    }
    if login(source.get("user")) != account || comment_body(&source)?.as_deref() != Some(expected) {
        return Ok(false);
    }
    let pull = api(
        client,
        &api_args(&[&format!("repos/{repo}/issues/{source_number}")]),
    )?;
    Ok(truthy(pull.get("pull_request")))
}

fn accepted_with_history<A: Api>(
    client: &mut A,
    comments: &[Value],
    repo: &str,
    number: u64,
    history: &HashMap<String, Vec<String>>,
) -> Result<HashSet<String>, String> {
    let mut accepted = HashSet::new();
    for comment in comments {
        let account = login(comment.get("user"));
        let Some(body) = comment_body(comment)? else {
            continue;
        };
        let Some(shas) = history.get(&account) else {
            continue;
        };
        if shas.is_empty() {
            if body == DECLARATION {
                accepted.insert(account);
            }
            continue;
        }
        let expected = historical_declaration(repo, shas);
        if body == expected
            || verified_previous_grant(client, repo, number, &account, &body, &expected)?
        {
            accepted.insert(account);
        }
    }
    Ok(accepted)
}

fn required_accounts(
    pr: &Value,
    commits: &[Value],
    mut resolve_coauthors: impl FnMut(&str) -> Result<HashMap<String, String>, String>,
) -> Result<HashSet<String>, String> {
    let mut accounts = HashSet::new();
    if !exempt(pr.get("user"), pr)? {
        accounts.insert(login(pr.get("user")));
    }
    for commit in commits {
        let author = commit.get("author");
        if !exempt(author, pr)? {
            accounts.insert(login(author));
        }
        let sha = string_field(commit, "sha", "commit")?;
        let message = commit
            .pointer("/commit/message")
            .and_then(Value::as_str)
            .ok_or_else(|| "GitHub response is missing commit.message".to_owned())?;
        let coauthors: HashSet<String> = trailers(message)?
            .into_iter()
            .filter_map(|(key, email)| (key == "co-authored-by").then_some(email))
            .collect();
        if !coauthors.is_empty() {
            let resolved = resolve_coauthors(sha)?;
            for email in coauthors {
                let account = resolved.get(&email).cloned().unwrap_or_default();
                if account != OWNER {
                    accounts.insert(account);
                }
            }
        }
    }
    accounts.remove("");
    Ok(accounts)
}

fn check_commit(
    commit: &Value,
    pr: &Value,
    accepted: &HashSet<String>,
    mut resolve_coauthors: impl FnMut(&str) -> Result<HashMap<String, String>, String>,
) -> Result<Vec<String>, String> {
    let sha = string_field(commit, "sha", "commit")?;
    let short_sha: String = sha.chars().take(8).collect();
    let author = commit.get("author");
    let data = commit
        .get("commit")
        .ok_or_else(|| "GitHub response is missing commit data".to_owned())?;
    let message = string_field(data, "message", "commit")?;
    let entries = trailers(message)?;
    let signed: HashSet<String> = entries
        .iter()
        .filter_map(|(key, email)| (key == "signed-off-by").then_some(email.clone()))
        .collect();
    let coauthors: HashSet<String> = entries
        .iter()
        .filter_map(|(key, email)| (key == "co-authored-by").then_some(email.clone()))
        .collect();
    let mut problems = Vec::new();
    if !exempt(author, pr)? {
        let account = login(author);
        if account.is_empty() || !accepted.contains(&account) {
            problems.push(format!(
                "Commit {short_sha} needs an unedited CLA comment from its GitHub author."
            ));
        }
        let email = data
            .pointer("/author/email")
            .and_then(Value::as_str)
            .ok_or_else(|| "GitHub response is missing commit.author.email".to_owned())?
            .to_lowercase();
        if !signed.contains(&email) {
            problems.push(format!(
                "Commit {short_sha} needs a matching author Signed-off-by trailer."
            ));
        }
    }
    if !coauthors.is_empty() {
        let accounts = resolve_coauthors(sha)?;
        let mut emails: Vec<String> = coauthors.into_iter().collect();
        emails.sort();
        for email in emails {
            if accounts.get(&email).is_some_and(|account| account == OWNER) {
                continue;
            }
            if !signed.contains(&email) {
                problems.push(format!(
                    "Commit {short_sha} needs a matching co-author Signed-off-by trailer."
                ));
            }
            if !accounts
                .get(&email)
                .is_some_and(|account| accepted.contains(account))
            {
                problems.push(format!(
                    "Commit {short_sha} needs an unedited CLA comment from each GitHub co-author."
                ));
            }
        }
    }
    Ok(problems)
}

fn check(
    pr: &Value,
    commits: &[Value],
    comments: &[Value],
    mut resolve_coauthors: impl FnMut(&str) -> Result<HashMap<String, String>, String>,
    accepted_override: Option<&HashSet<String>>,
) -> Result<Vec<String>, String> {
    let expected_count = pr
        .get("commits")
        .and_then(Value::as_u64)
        .ok_or_else(|| "GitHub pull request is missing its commit count".to_owned())?;
    let head_sha = pr
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub pull request is missing its head SHA".to_owned())?;
    if commits.len() as u64 != expected_count
        || commits.is_empty()
        || commits
            .last()
            .and_then(|commit| commit.get("sha"))
            .and_then(Value::as_str)
            != Some(head_sha)
    {
        return Ok(vec![
            "The complete commit list for the current pull request head is required.".to_owned(),
        ]);
    }
    let owned_acceptance;
    let accepted = if let Some(accepted) = accepted_override {
        accepted
    } else {
        owned_acceptance = acceptance_logins(comments)?;
        &owned_acceptance
    };
    let opener = pr.get("user");
    let mut problems = Vec::new();
    let opener_account = login(opener);
    if !exempt(opener, pr)? && (opener_account.is_empty() || !accepted.contains(&opener_account)) {
        problems.push(
            "The pull request author must post the unedited CLA comment shown in the check summary."
                .to_owned(),
        );
    }
    for commit in commits {
        problems.extend(check_commit(commit, pr, accepted, &mut resolve_coauthors)?);
    }
    Ok(problems)
}

fn targets_main(pr: &Value) -> bool {
    pr.get("state").and_then(Value::as_str) == Some("open")
        && pr.pointer("/base/ref").and_then(Value::as_str) == Some("main")
}

fn report_to(message: &str, summary: Option<&std::ffi::OsStr>) -> Result<(), String> {
    if let Some(summary) = summary {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(Path::new(summary))
            .map_err(|error| format!("could not open GitHub step summary: {error}"))?;
        writeln!(file, "{message}")
            .map_err(|error| format!("could not write GitHub step summary: {error}"))?;
    }
    Ok(())
}

fn report_declarations(
    repo: &str,
    history: &HashMap<String, Vec<String>>,
    accepted: &HashSet<String>,
    summary: Option<&std::ffi::OsStr>,
) -> Result<(), String> {
    let mut accounts: Vec<&String> = history.keys().collect();
    accounts.sort();
    for account in accounts {
        if accepted.contains(account) {
            continue;
        }
        let shas = history.get(account).expect("key came from map");
        let declaration = if shas.is_empty() {
            DECLARATION.to_owned()
        } else {
            historical_declaration(repo, shas)
        };
        let message = format!("### CLA declaration for {account}\n\n```text\n{declaration}\n```\n");
        println!("{message}");
        report_to(&message, summary)?;
    }
    Ok(())
}

fn publish<A: Api>(
    client: &mut A,
    repo: &str,
    sha: &str,
    state: &str,
    description: &str,
    run_id: Option<&str>,
) -> Result<(), String> {
    let run_id = run_id.ok_or_else(|| "GITHUB_RUN_ID is not set".to_owned())?;
    let response = api(
        client,
        &[
            format!("repos/{repo}/statuses/{sha}"),
            "--method".to_owned(),
            "POST".to_owned(),
            "-f".to_owned(),
            format!("state={state}"),
            "-f".to_owned(),
            format!("context={CONTEXT}"),
            "-f".to_owned(),
            format!("description={description}"),
            "-f".to_owned(),
            format!("target_url=https://github.com/{repo}/actions/runs/{run_id}"),
        ],
    )?;
    let _ = response;
    Ok(())
}

fn success_description(pr: &Value, accounts: &HashSet<String>) -> &'static str {
    if !accounts.is_empty() {
        "External contribution checks passed. The owner is exempt for their own work."
    } else if login(pr.get("user")) == OWNER {
        "Owner exempt for own work. No CLA comment or sign-off required."
    } else {
        "Approved project bot. No CLA comment or sign-off required."
    }
}

struct Checker<A> {
    api: A,
    repo: String,
    coauthors: HashMap<String, HashMap<String, String>>,
    run_id: Option<String>,
    summary: Option<std::ffi::OsString>,
}

impl<A: Api> Checker<A> {
    fn new(api: A, repo: &str) -> Self {
        Self {
            api,
            repo: repo.to_owned(),
            coauthors: HashMap::new(),
            run_id: None,
            summary: None,
        }
    }

    fn resolve_coauthors(&mut self, sha: &str) -> Result<HashMap<String, String>, String> {
        if let Some(accounts) = self.coauthors.get(sha) {
            return Ok(accounts.clone());
        }
        let accounts = coauthor_logins(&mut self.api, &self.repo, sha)?;
        self.coauthors.insert(sha.to_owned(), accounts.clone());
        Ok(accounts)
    }

    fn run_pr(&mut self, number: u64) -> Result<bool, String> {
        let pr_path = format!("repos/{}/pulls/{number}", self.repo);
        let comments_path = format!("repos/{}/issues/{number}/comments?per_page=100", self.repo);
        let pr = api(&mut self.api, &api_args(&[&pr_path]))?;
        if !targets_main(&pr) {
            println!("The pull request is closed or targets a branch other than main.");
            return Ok(true);
        }
        let head_sha = pr
            .pointer("/head/sha")
            .and_then(Value::as_str)
            .ok_or_else(|| "GitHub pull request is missing its head SHA".to_owned())?
            .to_owned();
        publish(
            &mut self.api,
            &self.repo,
            &head_sha,
            "pending",
            "Checking the contribution licence.",
            self.run_id.as_deref(),
        )?;

        let result = self.run_pr_after_pending(number, &pr_path, &comments_path, &pr, &head_sha);
        if let Err(error) = &result
            && let Err(publish_error) = publish(
                &mut self.api,
                &self.repo,
                &head_sha,
                "error",
                "Could not verify the contribution licence.",
                self.run_id.as_deref(),
            )
        {
            return Err(format!(
                "{error}; could not publish error status: {publish_error}"
            ));
        }
        result
    }

    fn run_pr_after_pending(
        &mut self,
        number: u64,
        pr_path: &str,
        comments_path: &str,
        pr: &Value,
        head_sha: &str,
    ) -> Result<bool, String> {
        let commits = pages(&mut self.api, &format!("{pr_path}/commits?per_page=100"))?;
        let accounts = {
            let mut resolver = |sha: &str| self.resolve_coauthors(sha);
            required_accounts(pr, &commits, &mut resolver)?
        };
        let comments = if accounts.is_empty() {
            Vec::new()
        } else {
            pages(&mut self.api, comments_path)?
        };
        let history = if accounts.is_empty() {
            HashMap::new()
        } else {
            history_for(&mut self.api, &self.repo, &accounts, HISTORICAL_BASELINE)?
        };
        let accepted =
            accepted_with_history(&mut self.api, &comments, &self.repo, number, &history)?;
        report_declarations(&self.repo, &history, &accepted, self.summary.as_deref())?;
        let problems = {
            let mut resolver = |sha: &str| self.resolve_coauthors(sha);
            check(pr, &commits, &comments, &mut resolver, Some(&accepted))?
        };
        let mut problems = problems;
        if problems.is_empty() {
            let open_pulls = pages(
                &mut self.api,
                &format!(
                    "repos/{}/pulls?state=open&base=main&per_page=100",
                    self.repo
                ),
            )?;
            let matching: Vec<u64> = open_pulls
                .iter()
                .filter(|pull| pull.pointer("/head/sha").and_then(Value::as_str) == Some(head_sha))
                .filter_map(|pull| pull.get("number").and_then(Value::as_u64))
                .collect();
            if matching != [number] {
                problems.push("Use a unique head commit for this pull request.".to_owned());
            }
            let current = api(&mut self.api, &api_args(&[pr_path]))?;
            if !targets_main(&current)
                || current.pointer("/head/sha").and_then(Value::as_str) != Some(head_sha)
            {
                problems.push("The pull request changed during the check.".to_owned());
            }
            if !accounts.is_empty() {
                let current_comments = pages(&mut self.api, comments_path)?;
                let current_accepted = accepted_with_history(
                    &mut self.api,
                    &current_comments,
                    &self.repo,
                    number,
                    &history,
                )?;
                if accepted != current_accepted {
                    problems.push("The CLA declarations changed during the check.".to_owned());
                }
            }
        }
        if !problems.is_empty() {
            for problem in problems {
                println!("::error::{problem}");
            }
            publish(
                &mut self.api,
                &self.repo,
                head_sha,
                "failure",
                "Contribution licence check failed. See CONTRIBUTING.md.",
                self.run_id.as_deref(),
            )?;
            return Ok(false);
        }
        let description = success_description(pr, &accounts);
        println!("{description}");
        report_to(description, self.summary.as_deref())?;
        publish(
            &mut self.api,
            &self.repo,
            head_sha,
            "success",
            description,
            self.run_id.as_deref(),
        )?;
        Ok(true)
    }

    fn linked_pull_requests(
        &mut self,
        source_number: u64,
        event: &Value,
    ) -> Result<Vec<u64>, String> {
        if !matches!(
            event.get("action").and_then(Value::as_str),
            Some("edited" | "deleted")
        ) {
            return Ok(Vec::new());
        }
        let comment = event
            .get("comment")
            .ok_or_else(|| "GitHub comment event is missing comment".to_owned())?;
        let old_body = event
            .pointer("/changes/body/from")
            .and_then(Value::as_str)
            .or_else(|| comment.get("body").and_then(Value::as_str))
            .ok_or_else(|| "GitHub comment event is missing its old body".to_owned())?;
        let grant_prefix = format!("{DECLARATION}\n\n{HISTORICAL_GRANT}\n\n");
        if !normalized_body(old_body).starts_with(&grant_prefix) {
            return Ok(Vec::new());
        }
        let comment_id = comment
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "GitHub comment event is missing comment.id".to_owned())?;
        let expected = format!(
            "{DECLARATION}\n\n{PREVIOUS_GRANT}https://github.com/{}/pull/{source_number}#issuecomment-{comment_id}",
            self.repo
        );
        let pulls = pages(
            &mut self.api,
            &format!(
                "repos/{}/pulls?state=open&base=main&per_page=100",
                self.repo
            ),
        )?;
        let mut affected = Vec::new();
        for pull in pulls {
            let number = pull
                .get("number")
                .and_then(Value::as_u64)
                .ok_or_else(|| "GitHub pull request is missing number".to_owned())?;
            if number == source_number {
                continue;
            }
            let comments = pages(
                &mut self.api,
                &format!("repos/{}/issues/{number}/comments?per_page=100", self.repo),
            )?;
            let mut linked = false;
            for item in comments {
                if comment_body(&item)?.as_deref() == Some(expected.as_str()) {
                    linked = true;
                    break;
                }
            }
            if linked {
                affected.push(number);
            }
        }
        Ok(affected)
    }
}

fn run_event(repo: &str, number: u64) -> Result<(), String> {
    let mut checker = Checker::new(GhApi, repo);
    checker.run_id = std::env::var("GITHUB_RUN_ID").ok();
    checker.summary = std::env::var_os("GITHUB_STEP_SUMMARY");
    let mut affected = match (
        std::env::var("GITHUB_EVENT_NAME"),
        std::env::var_os("GITHUB_EVENT_PATH"),
    ) {
        (Ok(name), Some(path)) if name == "issue_comment" => {
            let body = std::fs::read(path)
                .map_err(|error| format!("could not read GitHub event file: {error}"))?;
            let event: Value = serde_json::from_slice(&body)
                .map_err(|error| format!("could not parse GitHub event JSON: {error}"))?;
            checker.linked_pull_requests(number, &event)?
        }
        _ => Vec::new(),
    };
    let mut failed = Vec::new();
    affected.push(number);
    for target in affected {
        match checker.run_pr(target) {
            Ok(true) => {}
            Ok(false) => failed.push(format!(
                "pull request {target} failed the contribution licence check"
            )),
            Err(error) => {
                eprintln!("Could not verify CLA status for pull request {target}: {error}");
                failed.push(format!("pull request {target}: {error}"));
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    if args.len() != 2 {
        return Err("usage: cargo xtask cla OWNER/REPO NUMBER".to_owned());
    }
    repo_parts(&args[0])?;
    let number = args[1]
        .parse::<u64>()
        .map_err(|error| format!("invalid pull request number {}: {error}", args[1]))?;
    run_event(&args[0], number)
}

#[cfg(test)]
mod tests;
