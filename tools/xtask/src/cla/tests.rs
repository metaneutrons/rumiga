use super::*;
use serde_json::json;
use std::collections::VecDeque;

#[derive(Default)]
struct FakeApi {
    responses: VecDeque<Value>,
    calls: Vec<Vec<String>>,
}

impl FakeApi {
    fn with_responses(responses: impl IntoIterator<Item = Value>) -> Self {
        Self {
            responses: responses.into_iter().collect(),
            calls: Vec::new(),
        }
    }

    fn remaining(&self) -> usize {
        self.responses.len()
    }
}

impl Api for FakeApi {
    fn call(&mut self, args: &[String]) -> Result<Value, String> {
        self.calls.push(args.to_vec());
        self.responses
            .pop_front()
            .ok_or_else(|| format!("unexpected mocked gh api call: {args:?}"))
    }
}

fn user(login: &str) -> Value {
    json!({
        "login": login,
        "type": if login.ends_with("[bot]") { "Bot" } else { "User" }
    })
}

fn commit(login: &str, sha: &str, trailers: &str) -> Value {
    let email = format!("{login}@example.org");
    json!({
        "sha": sha,
        "author": user(login),
        "commit": {
            "author": {"name": login, "email": email},
            "message": format!("fix: exercise checker\n\n{trailers}")
        }
    })
}

fn acceptance(login: &str, edited: bool) -> Value {
    json!({
        "user": user(login),
        "body": DECLARATION,
        "created_at": "2026-12-03T14:00:00Z",
        "updated_at": if edited { "2026-12-03T14:00:01Z" } else { "2026-12-03T14:00:00Z" }
    })
}

fn pull(opener: &str, commits: &[Value], internal: bool) -> Value {
    json!({
        "user": user(opener),
        "commits": commits.len(),
        "body_html": "",
        "body": "",
        "head": {
            "repo": {"id": if internal { 1 } else { 2 }},
            "sha": commits.last().and_then(|item| item.get("sha")).cloned()
        },
        "base": {"repo": {"id": 1}}
    })
}

fn resolved(entries: &[(&str, &str)]) -> HashMap<String, String> {
    entries
        .iter()
        .map(|(email, account)| ((*email).to_owned(), (*account).to_owned()))
        .collect()
}

fn check_case(
    pr: &Value,
    commits: &[Value],
    comments: &[Value],
    accounts: &HashMap<String, String>,
) -> Vec<String> {
    check(pr, commits, comments, |_| Ok(accounts.clone()), None)
        .expect("checker input should be valid")
}

fn pages_response(items: impl IntoIterator<Item = Value>) -> Value {
    let items: Vec<Value> = items.into_iter().collect();
    json!([items])
}

fn status_response() -> Value {
    json!({"url": "https://api.github.com/status"})
}

#[test]
fn external_author_needs_authenticated_acceptance_and_signoff() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    assert_eq!(
        check_case(
            &pull("alice", std::slice::from_ref(&c), false),
            &[c],
            &[acceptance("alice", false)],
            &HashMap::new(),
        ),
        Vec::<String>::new()
    );
}

#[test]
fn edited_or_description_cannot_substitute_for_acceptance() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    let mut pr = pull("alice", std::slice::from_ref(&c), false);
    pr["body"] = json!(format!("- [x] {DECLARATION}"));
    let problems = check_case(&pr, std::slice::from_ref(&c), &[], &HashMap::new());
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("unedited CLA comment"))
    );
    let problems = check_case(
        &pull("alice", std::slice::from_ref(&c), false),
        &[c],
        &[acceptance("alice", true)],
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("unedited CLA comment"))
    );
}

#[test]
fn every_human_commit_author_needs_a_matching_signoff() {
    let c = commit("alice", "0123456789abcdef", "");
    let problems = check_case(
        &pull("alice", std::slice::from_ref(&c), false),
        &[c],
        &[acceptance("alice", false)],
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("Signed-off-by"))
    );
}

#[test]
fn mixed_trailer_block_checks_coauthor_and_signoff() {
    let mut c = commit(
        "alice",
        "0123456789abcdef",
        "Co-authored-by: Bob <bob@example.org>\nSigned-off-by: alice <alice@example.org>",
    );
    let comments = [acceptance("alice", false), acceptance("bob-account", false)];
    let problems = check_case(
        &pull("alice", std::slice::from_ref(&c), false),
        std::slice::from_ref(&c),
        &comments,
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("co-author Signed-off-by"))
    );
    c["commit"]["message"] = json!(format!(
        "{}\nSigned-off-by: Bob <bob@example.org>",
        c.pointer("/commit/message")
            .and_then(Value::as_str)
            .unwrap()
    ));
    let accounts = resolved(&[("bob@example.org", "bob-account")]);
    assert_eq!(
        check_case(
            &pull("alice", std::slice::from_ref(&c), false),
            std::slice::from_ref(&c),
            &comments,
            &accounts,
        ),
        Vec::<String>::new()
    );
    let impostor_comments = [
        acceptance("alice", false),
        acceptance("different-account", false),
    ];
    assert_ne!(
        check_case(
            &pull("alice", std::slice::from_ref(&c), false),
            &[c],
            &impostor_comments,
            &accounts,
        ),
        Vec::<String>::new()
    );
}

#[test]
fn coauthor_identity_is_not_exempt_by_name() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Co-authored-by: Alice Bot <bot@example.org>\nSigned-off-by: alice <alice@example.org>",
    );
    let problems = check_case(
        &pull("alice", std::slice::from_ref(&c), false),
        &[c],
        &[acceptance("alice", false)],
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("GitHub co-author"))
    );
}

#[test]
fn trailers_inside_code_are_not_signoffs() {
    let mut c = commit("alice", "0123456789abcdef", "");
    c["commit"]["message"] =
        json!("fix: exercise checker\n\n```\nSigned-off-by: alice <alice@example.org>\n```");
    let problems = check_case(
        &pull("alice", std::slice::from_ref(&c), false),
        &[c],
        &[acceptance("alice", false)],
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("Signed-off-by"))
    );
}

#[test]
fn incomplete_commit_api_fails_closed() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    let mut pr = pull("alice", std::slice::from_ref(&c), false);
    pr["commits"] = json!(2);
    let problems = check_case(&pr, &[c], &[acceptance("alice", false)], &HashMap::new());
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("complete commit list"))
    );
}

#[test]
fn project_owner_is_exempt_on_internal_and_fork_pulls() {
    let c = commit(OWNER, "0123456789abcdef", "");
    for internal in [false, true] {
        assert_eq!(
            check_case(
                &pull(OWNER, std::slice::from_ref(&c), internal),
                std::slice::from_ref(&c),
                &[],
                &HashMap::new()
            ),
            Vec::<String>::new()
        );
    }
}

#[test]
fn owner_only_run_verifies_head_without_requesting_a_declaration() {
    let c = commit(OWNER, "0123456789abcdef", "");
    for internal in [true, false] {
        let mut pr = pull(OWNER, std::slice::from_ref(&c), internal);
        pr["number"] = json!(1);
        pr["state"] = json!("open");
        pr["base"]["ref"] = json!("main");
        let responses = [
            pr.clone(),
            status_response(),
            pages_response([c.clone()]),
            pages_response([pr.clone()]),
            pr.clone(),
            status_response(),
        ];
        let mut checker = Checker::new(FakeApi::with_responses(responses), "owner/repo");
        checker.run_id = Some("1".to_owned());
        assert!(checker.run_pr(1).unwrap());
        assert_eq!(checker.api.remaining(), 0);
        assert_eq!(checker.api.calls.len(), 6);
        assert!(!checker.api.calls.iter().any(|call| {
            call.first()
                .is_some_and(|path| path.contains("/comments") || path == "graphql")
        }));
        assert!(checker.api.calls[1].contains(&"context=contribution-licence/v1".to_owned()));

        let mut incomplete = pr.clone();
        incomplete["commits"] = json!(2);
        let responses = [
            incomplete,
            status_response(),
            pages_response([c.clone()]),
            status_response(),
        ];
        let mut checker = Checker::new(FakeApi::with_responses(responses), "owner/repo");
        checker.run_id = Some("1".to_owned());
        assert!(!checker.run_pr(1).unwrap());
        assert_eq!(checker.api.calls.last().unwrap()[4], "state=failure");
    }
}

#[test]
fn unlinked_author_cannot_claim_the_owner_exemption() {
    let mut c = commit(OWNER, "0123456789abcdef", "");
    c["author"] = Value::Null;
    assert_ne!(
        check_case(
            &pull(OWNER, std::slice::from_ref(&c), true),
            std::slice::from_ref(&c),
            &[],
            &HashMap::new(),
        ),
        Vec::<String>::new()
    );
    let c = commit(
        OWNER,
        "0123456789abcdef",
        &format!("Co-authored-by: {OWNER} <unknown@example.org>"),
    );
    assert_ne!(
        check_case(
            &pull(OWNER, std::slice::from_ref(&c), false),
            &[c],
            &[],
            &HashMap::new(),
        ),
        Vec::<String>::new()
    );
}

#[test]
fn owner_followup_does_not_exempt_external_author() {
    let mut external = commit("alice", "external", "");
    let owner = commit(OWNER, "owner", "");
    let commits = [external.clone(), owner];
    let pr = pull("alice", &commits, false);
    let problems = check_case(&pr, &commits, &[acceptance(OWNER, false)], &HashMap::new());
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("pull request author"))
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("Commit external needs an unedited CLA"))
    );
    assert!(
        problems.iter().any(
            |problem| problem.contains("Commit external needs a matching author Signed-off-by")
        )
    );
    assert!(
        !problems
            .iter()
            .any(|problem| problem.starts_with("Commit owner"))
    );

    external["commit"]["message"] =
        json!("fix: exercise checker\n\nSigned-off-by: maintainer <metaneutrons@example.org>");
    let mut commits = [external.clone(), commit(OWNER, "owner", "")];
    let problems = check_case(
        &pull("alice", &commits, false),
        &commits,
        &[acceptance("alice", false)],
        &HashMap::new(),
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("matching author Signed-off-by"))
    );
    external["commit"]["message"] =
        json!("fix: exercise checker\n\nSigned-off-by: Alice <alice@example.org>");
    commits[0] = external;
    assert_eq!(
        check_case(
            &pull("alice", &commits, false),
            &commits,
            &[acceptance("alice", false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        required_accounts(&pull("alice", &commits, false), &commits, |_| Ok(
            HashMap::new()
        ))
        .unwrap(),
        HashSet::from(["alice".to_owned()])
    );
}

#[test]
fn external_opener_still_needs_acceptance_with_only_owner_commits() {
    let c = commit(OWNER, "0123456789abcdef", "");
    let pr = pull("alice", std::slice::from_ref(&c), false);
    assert_ne!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[acceptance(OWNER, false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        check_case(&pr, &[c], &[acceptance("alice", false)], &HashMap::new()),
        Vec::<String>::new()
    );
}

#[test]
fn owner_opened_pull_still_checks_external_commit() {
    let mut c = commit("alice", "0123456789abcdef", "");
    let pr = pull(OWNER, std::slice::from_ref(&c), true);
    assert_ne!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[acceptance(OWNER, false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    c["commit"]["message"] =
        json!("fix: exercise checker\n\nSigned-off-by: Alice <alice@example.org>");
    assert_eq!(
        check_case(&pr, &[c], &[acceptance("alice", false)], &HashMap::new()),
        Vec::<String>::new()
    );
}

#[test]
fn owner_commit_still_checks_external_coauthor() {
    let mut c = commit(
        OWNER,
        "0123456789abcdef",
        "Co-authored-by: Alice <alice@example.org>",
    );
    let pr = pull(OWNER, std::slice::from_ref(&c), false);
    let accounts = resolved(&[("alice@example.org", "alice")]);
    let problems = check_case(
        &pr,
        std::slice::from_ref(&c),
        &[acceptance(OWNER, false)],
        &accounts,
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("co-author Signed-off-by"))
    );
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("GitHub co-author"))
    );
    c["commit"]["message"] = json!(format!(
        "{}\nSigned-off-by: Alice <alice@example.org>",
        c.pointer("/commit/message")
            .and_then(Value::as_str)
            .unwrap()
    ));
    assert_eq!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[acceptance("alice", false)],
            &accounts
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        required_accounts(&pr, &[c], |_| Ok(accounts.clone())).unwrap(),
        HashSet::from(["alice".to_owned()])
    );
}

#[test]
fn owner_coauthor_is_exempt_but_external_author_is_not() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        &format!("Co-authored-by: Maintainer <{OWNER}@example.org>"),
    );
    let pr = pull("alice", std::slice::from_ref(&c), false);
    let accounts = resolved(&[("metaneutrons@example.org", OWNER)]);
    assert_ne!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[acceptance(OWNER, false)],
            &accounts
        ),
        Vec::<String>::new()
    );
    let mut c = c;
    c["commit"]["message"] = json!(format!(
        "{}\nSigned-off-by: Alice <alice@example.org>",
        c.pointer("/commit/message")
            .and_then(Value::as_str)
            .unwrap()
    ));
    assert_eq!(
        check_case(&pr, &[c.clone()], &[acceptance("alice", false)], &accounts),
        Vec::<String>::new()
    );
    assert_eq!(
        required_accounts(&pr, &[c], |_| Ok(accounts.clone())).unwrap(),
        HashSet::from(["alice".to_owned()])
    );
}

#[test]
fn only_the_project_bot_is_exempt_on_internal_owner_or_bot_pull_requests() {
    let maintainer = commit(OWNER, "maintainer", "");
    let bot = commit("dependabot[bot]", "bot", "");
    assert_eq!(
        check_case(
            &pull("dependabot[bot]", std::slice::from_ref(&bot), true),
            std::slice::from_ref(&bot),
            &[],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    assert_ne!(
        check_case(
            &pull("alice", std::slice::from_ref(&bot), false),
            std::slice::from_ref(&bot),
            &[acceptance("alice", false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    let releases = [bot, maintainer];
    assert_eq!(
        check_case(
            &pull("dependabot[bot]", &releases, true),
            &releases,
            &[],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    let unknown = commit("other[bot]", "unknown", "");
    assert_ne!(
        check_case(
            &pull("other[bot]", std::slice::from_ref(&unknown), false),
            &[unknown],
            &[],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
}

#[test]
fn external_opener_must_accept_even_when_only_commit_author_signed() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    let pr = pull("bob", std::slice::from_ref(&c), false);
    assert_ne!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[acceptance("alice", false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        check_case(
            &pr,
            &[c],
            &[acceptance("alice", false), acceptance("bob", false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
}

#[test]
fn status_uses_current_head_and_rechecks_acceptances() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    let mut pr = pull("alice", std::slice::from_ref(&c), false);
    pr["number"] = json!(1);
    pr["state"] = json!("open");
    pr["base"]["ref"] = json!("main");
    pr["merge_commit_sha"] = Value::Null;
    let responses = [
        pr.clone(),
        status_response(),
        pages_response([c]),
        pages_response([acceptance("alice", false)]),
        pages_response([pr.clone()]),
        pr,
        pages_response([acceptance("alice", false)]),
        status_response(),
    ];
    let mut checker = Checker::new(FakeApi::with_responses(responses), "owner/repo");
    checker.run_id = Some("1".to_owned());
    assert!(checker.run_pr(1).unwrap());
    assert_eq!(checker.api.calls[1][4], "state=pending");
    assert_eq!(checker.api.calls.last().unwrap()[4], "state=success");
    assert!(
        checker
            .api
            .calls
            .last()
            .unwrap()
            .contains(&format!("context={CONTEXT}"))
    );
}

#[test]
fn obsolete_comment_does_not_accept_the_current_cla() {
    let c = commit(
        "alice",
        "0123456789abcdef",
        "Signed-off-by: alice <alice@example.org>",
    );
    let mut old = acceptance("alice", false);
    old["body"] = json!(
        "I accept CONTRIBUTION-LICENSE v1 for my contribution to this pull request, including Fabian Schmieder's right to use, relicense, and sublicense it without copyleft."
    );
    let pr = pull("alice", std::slice::from_ref(&c), false);
    assert_ne!(
        check_case(
            &pr,
            std::slice::from_ref(&c),
            &[old.clone()],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        check_case(
            &pr,
            &[c],
            &[old, acceptance("alice", false)],
            &HashMap::new()
        ),
        Vec::<String>::new()
    );
}

#[test]
fn publish_uses_the_configured_status_context() {
    let mut api = FakeApi::with_responses([status_response()]);
    publish(
        &mut api,
        "owner/repo",
        "head",
        "success",
        "Verified",
        Some("1"),
    )
    .unwrap();
    assert_eq!(api.calls[0][0], "repos/owner/repo/statuses/head");
    assert!(api.calls[0].contains(&format!("context={CONTEXT}")));
    assert!(
        api.calls[0]
            .contains(&"target_url=https://github.com/owner/repo/actions/runs/1".to_owned())
    );
}

#[test]
fn returning_contributor_must_grant_the_exact_historical_list() {
    let repo = "owner/repo";
    let history = HashMap::from([
        ("alice".to_owned(), vec!["a".repeat(40), "b".repeat(40)]),
        ("bob".to_owned(), Vec::new()),
    ]);
    let expected = historical_declaration(repo, &history["alice"]);
    let mut api = FakeApi::default();
    assert_eq!(
        accepted_with_history(
            &mut api,
            &[acceptance("alice", false), acceptance("bob", false)],
            repo,
            8,
            &history
        )
        .unwrap(),
        HashSet::from(["bob".to_owned()])
    );
    let mut wrong = acceptance("alice", false);
    wrong["body"] = json!(expected.replace(&"b".repeat(40), &"c".repeat(40)));
    assert!(
        accepted_with_history(&mut api, &[wrong], repo, 8, &history)
            .unwrap()
            .is_empty()
    );
    let mut full = acceptance("alice", false);
    full["body"] = json!(expected);
    assert_eq!(
        accepted_with_history(&mut api, &[full.clone()], repo, 8, &history).unwrap(),
        HashSet::from(["alice".to_owned()])
    );
    full["user"] = user("bob");
    assert!(
        accepted_with_history(&mut api, &[full.clone()], repo, 8, &history)
            .unwrap()
            .is_empty()
    );
    full["user"] = user("alice");
    full["updated_at"] = json!("edited");
    assert!(
        accepted_with_history(&mut api, &[full], repo, 8, &history)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn later_pull_can_link_original_grant_from_same_author() {
    let repo = "owner/repo";
    let shas = vec!["a".repeat(40)];
    let history = HashMap::from([("alice".to_owned(), shas.clone())]);
    let mut original = acceptance("alice", false);
    original["body"] = json!(historical_declaration(repo, &shas));
    original["issue_url"] = json!("https://api.github.com/repos/owner/repo/issues/7");
    let mut followup = acceptance("alice", false);
    followup["body"] = json!(format!(
        "{DECLARATION}\n\n{PREVIOUS_GRANT}https://github.com/owner/repo/pull/7#issuecomment-42"
    ));
    let mut api = FakeApi::with_responses([
        original.clone(),
        json!({"pull_request": {"url": "test"}}),
        original.clone(),
    ]);
    assert_eq!(
        accepted_with_history(&mut api, &[followup.clone()], repo, 8, &history).unwrap(),
        HashSet::from(["alice".to_owned()])
    );
    assert!(
        accepted_with_history(&mut api, &[followup.clone()], repo, 7, &history)
            .unwrap()
            .is_empty()
    );
    original["user"] = user("someone-else");
    let mut api = FakeApi::with_responses([original]);
    assert!(
        accepted_with_history(&mut api, &[followup], repo, 8, &history)
            .unwrap()
            .is_empty()
    );
}

fn history_page(nodes: &[Value], has_next: bool, cursor: Option<&str>) -> Value {
    json!({
        "data": {"repository": {"object": {"history": {
        "nodes": nodes,
            "pageInfo": {"hasNextPage": has_next, "endCursor": cursor}
        }}}}
    })
}

fn historical_commit(sha: &str, accounts: &[&str]) -> Value {
    let nodes: Vec<Value> = accounts
        .iter()
        .map(|account| json!({"user": user(account)}))
        .collect();
    json!({"oid": sha, "authors": {"nodes": nodes, "totalCount": accounts.len()}})
}

#[test]
fn historical_inventory_paginates_and_includes_coauthors() {
    let accounts = HashSet::from(["alice".to_owned(), "bob".to_owned()]);
    let mut api = FakeApi::with_responses([
        history_page(
            &[historical_commit("b", &["someone-else", "alice"])],
            true,
            Some("page-two"),
        ),
        history_page(&[historical_commit("a", &["alice"])], false, None),
    ]);
    assert_eq!(
        history_for(&mut api, "owner/repo", &accounts, &"a".repeat(40)).unwrap(),
        HashMap::from([
            ("alice".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
            ("bob".to_owned(), Vec::new()),
        ])
    );
    assert!(
        api.calls[1]
            .iter()
            .any(|argument| argument == "cursor=page-two")
    );
}

#[test]
fn coauthor_resolution_uses_graphql_and_omits_primary_author() {
    let response = json!({
        "data": {"repository": {"object": {"authors": {
            "totalCount": 3,
            "nodes": [
                {"email": "alice@example.org", "user": user("alice")},
                {"email": "bob@example.org", "user": user("bob")},
                {"email": "metaneutrons@example.org", "user": user(OWNER)}
            ]
        }}}}
    });
    let mut api = FakeApi::with_responses([response]);
    assert_eq!(
        coauthor_logins(&mut api, "owner/repo", "sha").unwrap(),
        resolved(&[
            ("bob@example.org", "bob"),
            ("metaneutrons@example.org", OWNER)
        ])
    );
    assert!(api.calls[0].iter().any(|arg| arg == "owner=owner"));
    assert!(api.calls[0].iter().any(|arg| arg == "repo=repo"));
    assert!(api.calls[0].iter().any(|arg| arg == "sha=sha"));

    let mut api = FakeApi::with_responses([json!({
        "data": {"repository": {"object": {"authors": {
            "totalCount": 2,
            "nodes": [{"email": "alice@example.org", "user": user("alice")}]
        }}}}
    })]);
    assert!(
        coauthor_logins(&mut api, "owner/repo", "sha")
            .unwrap_err()
            .contains("every co-author")
    );
}

#[test]
fn greenfield_repository_has_no_historical_grant() {
    let accounts = HashSet::from(["alice".to_owned()]);
    let mut api = FakeApi::default();
    assert_eq!(
        history_for(&mut api, "owner/repo", &accounts, "").unwrap(),
        HashMap::from([("alice".to_owned(), Vec::new())])
    );
    assert_eq!(api.calls, Vec::<Vec<String>>::new());
}

fn linked_event(action: &str, source_body: &str) -> Value {
    json!({
        "action": action,
        "comment": {"id": 42, "body": source_body},
        "changes": {"body": {"from": source_body}}
    })
}

#[test]
fn editing_or_deleting_original_grant_rechecks_only_linking_pulls() {
    let original = historical_declaration("owner/repo", &["a".repeat(40)]);
    let proof = format!(
        "{DECLARATION}\n\n{PREVIOUS_GRANT}https://github.com/owner/repo/pull/7#issuecomment-42"
    );
    let pulls = pages_response([
        json!({"number": 7}),
        json!({"number": 8}),
        json!({"number": 9}),
        json!({"number": 10}),
    ]);
    let comment = |body: &str, edited: bool| {
        json!({
            "user": user("alice"),
            "body": body,
            "created_at": "2026-12-03T14:00:00Z",
            "updated_at": if edited { "2026-12-03T14:00:01Z" } else { "2026-12-03T14:00:00Z" }
        })
    };
    let responses = || {
        [
            pulls.clone(),
            pages_response([comment(&proof, false)]),
            pages_response([acceptance("alice", false)]),
            pages_response([comment(&proof, true)]),
        ]
    };
    let mut checker = Checker::new(FakeApi::with_responses(responses()), "owner/repo");
    assert_eq!(
        checker
            .linked_pull_requests(7, &linked_event("edited", &original))
            .unwrap(),
        [8]
    );
    let mut checker = Checker::new(FakeApi::with_responses(responses()), "owner/repo");
    assert_eq!(
        checker
            .linked_pull_requests(7, &linked_event("deleted", &original))
            .unwrap(),
        [8]
    );
    let mut checker = Checker::new(FakeApi::default(), "owner/repo");
    assert_eq!(
        checker
            .linked_pull_requests(7, &linked_event("created", &original))
            .unwrap(),
        Vec::<u64>::new()
    );
}

#[test]
fn malformed_history_pagination_fails_closed() {
    let accounts = HashSet::from(["alice".to_owned()]);
    let mut api = FakeApi::with_responses([
        history_page(&[], true, Some("page-one")),
        history_page(&[], true, Some("page-one")),
    ]);
    assert!(
        history_for(&mut api, "owner/repo", &accounts, "baseline")
            .unwrap_err()
            .contains("next history page")
    );
    let mut invalid = history_page(&[historical_commit("a", &["alice"])], false, None);
    invalid["data"]["repository"]["object"]["history"]["nodes"][0]["authors"]["totalCount"] =
        json!(2);
    let mut api = FakeApi::with_responses([invalid]);
    assert!(
        history_for(&mut api, "owner/repo", &accounts, "baseline")
            .unwrap_err()
            .contains("every historical author")
    );
}
