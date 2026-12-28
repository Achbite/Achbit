use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;

#[derive(Default)]
struct Fixture {
    replies: RefCell<VecDeque<Value>>,
    calls: RefCell<Vec<(Method, String, Option<Value>)>>,
}
impl Api for Fixture {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> ToolResult<Value> {
        self.calls.borrow_mut().push((method, path.into(), body));
        if path == "/user" {
            return Ok(json!({"login":"tester"}));
        }
        self.replies.borrow_mut().pop_front().ok_or_else(unknown)
    }
}
impl Fixture {
    fn with(replies: Vec<Value>) -> Self {
        Self {
            replies: RefCell::new(replies.into()),
            ..Default::default()
        }
    }
    fn writes(&self) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|(m, _, _)| m != Method::GET)
            .count()
    }
}
#[test]
fn checks_carry_job_ids_and_page_through_both_status_sources() {
    let api = Fixture::with(vec![
        json!({"total_count":1,"check_runs":[{"id":8,"name":"compile","conclusion":"failure","details_url":"https://github.com/org/repo/actions/runs/5/job/42?context=check"}]}),
        json!({"total_count":31,"statuses":[{"context":"build","state":"pending"}],"state":"pending"}),
    ]);
    let result = ci::checks(&api, &json!({"repository":"org/repo","sha":"a".repeat(40)})).unwrap();
    assert_eq!(result["checkRuns"][0]["jobId"], 42);
    assert_eq!(result["nextPage"], 2);
    assert_eq!(result["commitState"], "pending");
    assert_eq!(api.writes(), 0);
}

#[test]
fn checks_only_ignore_case_in_the_actions_repository_name() {
    let commit = "a".repeat(40);
    let input = json!({"repository":"owner/Repo","sha":commit});
    for (url, job) in [
        (
            "https://github.com/Owner/repo/actions/runs/1/job/42#step:2:3",
            Some(42),
        ),
        ("https://github.com/Other/Repo/actions/runs/1/job/42", None),
        ("https://github.com/owner/Repo2/actions/runs/1/job/42", None),
        ("https://github.com/owner/Repo/checks/1", None),
        ("https://example.com/owner/Repo/actions/runs/1/job/42", None),
        ("http://github.com/owner/Repo/actions/runs/1/job/42", None),
        ("https://github.com/owner/Repo/Actions/runs/1/job/42", None),
        (
            "https://github.com/owner/Repo/actions/runs/1?next=/job/42",
            None,
        ),
        (
            "https://github.com/owner/Repo/actions/runs/bad/job/42",
            None,
        ),
        ("https://github.com/owner/Repo/actions/runs/1/job/0", None),
        ("https://github.com/owner/Repo/actions/runs/1/job/+42", None),
        ("https://github.com/owner/Repo/actions/runs/1/job/42x", None),
    ] {
        let api = Fixture::with(vec![
            json!({"total_count":1,"check_runs":[{"id":8,"details_url":url}]}),
            json!({"total_count":0,"statuses":[]}),
        ]);
        let result = ci::checks(&api, &input).unwrap();
        assert_eq!(result["checkRuns"][0]["id"], 8);
        assert_eq!(result["checkRuns"][0]["jobId"], json!(job), "{url}");
        assert_eq!(
            api.calls.borrow()[0].1,
            format!("/repos/owner/Repo/commits/{commit}/check-runs?per_page=30&page=1")
        );
    }
}

fn target() -> Value {
    json!({"repository":"org/repo","account":"tester","number":4,"base":"main","headSha":"a".repeat(40),"method":"merge"})
}
fn live() -> Value {
    json!({"number":4,"state":"open","draft":false,"merged":false,"head":{"sha":"a".repeat(40)},"base":{"ref":"main"}})
}
#[test]
fn merge_pins_head_and_reads_back_before_reporting_success() {
    let mut after = live();
    after["merged"] = json!(true);
    after["merge_commit_sha"] = json!("b".repeat(40));
    let api = Fixture::with(vec![
        json!({"delete_branch_on_merge":false}),
        live(),
        json!({"sha":"b".repeat(40)}),
        after,
    ]);
    assert_eq!(
        submit(&api, "pr.merge", &target()).unwrap()["state"],
        "merged"
    );
    assert_eq!(api.writes(), 1);
    assert_eq!(
        api.calls.borrow()[3],
        (
            Method::PUT,
            "/repos/org/repo/pulls/4/merge".into(),
            Some(json!({"sha":"a".repeat(40),"merge_method":"merge"}))
        )
    );
    assert_eq!(api.calls.borrow()[4].0, Method::GET);
}
#[test]
fn queued_or_unconfirmed_is_not_merged_and_never_replayed() {
    for queued in [true, false] {
        let mut replies = vec![
            json!({"delete_branch_on_merge":false}),
            live(),
            json!({"httpStatus":202}),
        ];
        if queued {
            replies.push(live());
        }
        let api = Fixture::with(replies);
        let result = submit(&api, "pr.merge", &target());
        if queued {
            assert_eq!(result.unwrap()["state"], "queued");
        } else {
            assert_eq!(result.unwrap_err().code, "github_write_unconfirmed");
        }
        assert_eq!(api.writes(), 1);
    }
}
#[test]
fn rejects_retargeting_and_unsafe_merges_before_write() {
    for (key, bad) in [
        ("repository", json!("org/..")),
        ("account", json!("other")),
        ("number", json!(0)),
        ("base", json!("dev")),
        ("headSha", json!("c".repeat(40))),
        ("method", json!("force")),
        ("url", json!("anything")),
    ] {
        let mut input = target();
        input[key] = bad;
        let api = Fixture::with(vec![json!({"delete_branch_on_merge":false}), live()]);
        assert!(submit(&api, "pr.merge", &input).is_err(), "{key}");
        assert_eq!(api.writes(), 0);
    }
    let api = Fixture::with(vec![json!({"delete_branch_on_merge":true})]);
    assert_eq!(
        submit(&api, "pr.merge", &target()).unwrap_err().code,
        "github_branch_policy"
    );
    assert_eq!(api.writes(), 0);
}
#[test]
fn edits_require_the_current_resource_and_only_send_changed_fields() {
    let input = json!({"repository":"org/repo","account":"tester","number":4,"state":"closed","expectedUpdatedAt":"now"});
    for old in [
        json!({"number":4,"updated_at":"old"}),
        json!({"number":4,"updated_at":"now","pull_request":{}}),
    ] {
        let api = Fixture::with(vec![old]);
        assert_eq!(
            submit(&api, "issue.update", &input).unwrap_err().code,
            "github_target_changed"
        );
        assert_eq!(api.writes(), 0);
    }
    for kind in ["issue.update", "pr.update"] {
        let api = Fixture::with(vec![
            json!({"number":4,"updated_at":"now"}),
            json!({"id":1,"html_url":"url","number":4,"user":{"login":"author"},"state":"closed"}),
        ]);
        submit(&api, kind, &input).unwrap();
        assert_eq!(api.calls.borrow()[2].2, Some(json!({"state":"closed"})));
    }
}
#[test]
fn creates_and_review_use_exact_paths_and_no_account_in_body() {
    for (kind, path, extra) in [
        ("issue.create", "issues", json!({"title":"issue"})),
        (
            "pr.create",
            "pulls",
            json!({"title":"PR","head":"topic","base":"main"}),
        ),
        ("comment", "issues/4/comments", json!({"number":4})),
        (
            "pr.review",
            "pulls/4/reviews",
            json!({"number":4,"headSha":"a".repeat(40),"event":"COMMENT"}),
        ),
    ] {
        let mut input = json!({"repository":"org/repo","account":"tester","body":"a\nb"});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut replies = Vec::new();
        if kind == "pr.review" {
            replies.push(live());
        }
        replies.push(json!({"id":1,"number":4,"html_url":"url","user":{"login":"tester"},"title":input["title"],"body":"a\nb","draft":true,"head":{"ref":"topic"},"base":{"ref":"main"},"commit_id":input["headSha"],"state":"COMMENTED"}));
        let api = Fixture::with(replies);
        submit(&api, kind, &input).unwrap();
        assert_eq!(api.writes(), 1);
        let (method, endpoint, payload) = api.calls.borrow().last().unwrap().clone();
        assert_eq!(endpoint, format!("/repos/org/repo/{path}"));
        assert_eq!(method, Method::POST);
        let payload = payload.unwrap();
        assert_eq!(payload["body"], "a\nb");
        assert!(payload.get("account").is_none());
        if kind == "pr.create" {
            assert_eq!(payload["draft"], true);
        }
    }
}
#[test]
fn explicit_auth_and_status_are_distinct_from_anonymous_access() {
    assert_eq!(
        access("auth.status", &json!({}), None, false)
            .unwrap()
            .unwrap()["connected"],
        false
    );
    for name in ["auth.status", "read", "search", "checks"] {
        assert_eq!(
            access(name, &json!({}), None, true).unwrap_err().code,
            "github_auth_required"
        );
    }
    assert_eq!(
        access("search", &json!({"kind":"code","query":"foo"}), None, false)
            .unwrap_err()
            .code,
        "github_code_search_auth_required"
    );
    assert_eq!(
        access("comment", &json!({}), None, false).unwrap_err().code,
        "github_auth_required"
    );
}

#[test]
fn merge_uses_one_canonical_head_and_checks_both_commit_ids_after_the_write() {
    let mut input = target();
    input["headSha"] = json!("Aa".repeat(20));
    for (head, merged, reply, confirmed) in [
        ("A", "B".repeat(40), json!({"sha":"b".repeat(40)}), true),
        ("a", "b".repeat(40), json!({}), true),
        ("c", "b".repeat(40), json!({"sha":"b".repeat(40)}), false),
        ("a", "c".repeat(40), json!({"sha":"b".repeat(40)}), false),
        ("a", "ä".repeat(20), json!({"sha":"ä".repeat(20)}), false),
        ("a", "b".repeat(39), json!({}), false),
    ] {
        let mut after = live();
        after["head"]["sha"] = json!(head.repeat(40));
        after["merged"] = json!(true);
        after["merge_commit_sha"] = json!(merged);
        let api = Fixture::with(vec![
            json!({"delete_branch_on_merge":false}),
            live(),
            reply,
            after,
        ]);
        let result = submit(&api, "pr.merge", &input);
        if confirmed {
            assert_eq!(result.unwrap()["state"], "merged");
        } else {
            assert_eq!(result.unwrap_err().code, "github_write_unconfirmed");
        }
        assert_eq!(api.writes(), 1);
        assert_eq!(
            api.calls.borrow()[3].2.as_ref().unwrap()["sha"],
            "a".repeat(40)
        );
        assert_eq!(input["headSha"], "Aa".repeat(20));
    }
}

#[test]
fn review_checks_the_pinned_head_before_submission_and_the_returned_commit_afterwards() {
    let mut input = json!({"repository":"org/repo","account":"tester","number":4,
        "event":"APPROVE","body":"Approved","headSha":"A".repeat(40)});
    for (commit, confirmed) in [("Aa".repeat(20), true), ("b".repeat(40), false)] {
        let api = Fixture::with(vec![
            live(),
            json!({"id":1,"html_url":"url","user":{"login":"tester"},"state":"APPROVED","body":"Approved","commit_id":commit}),
        ]);
        let result = submit(&api, "pr.review", &input);
        if confirmed {
            assert_eq!(result.unwrap()["state"], "APPROVED");
        } else {
            assert_eq!(result.unwrap_err().code, "github_write_unconfirmed");
        }
        assert_eq!(api.writes(), 1);
        assert_eq!(
            api.calls.borrow()[2].2.as_ref().unwrap()["commit_id"],
            "a".repeat(40)
        );
        assert_eq!(input["headSha"], "A".repeat(40));
    }
    for (head, error) in [
        ("b".repeat(40), "github_target_changed"),
        ("a".repeat(39), "tool_input_invalid"),
        ("a".repeat(41), "tool_input_invalid"),
        ("ä".repeat(20), "tool_input_invalid"),
    ] {
        input["headSha"] = json!(head);
        let api = Fixture::with(vec![live()]);
        assert_eq!(submit(&api, "pr.review", &input).unwrap_err().code, error);
        assert_eq!(api.writes(), 0);
    }
}

#[test]
fn created_resources_must_confirm_the_author_and_resource_identity_without_retrying() {
    let input = json!({"repository":"org/repo","account":"tester","title":"Issue","body":"body"});
    let receipt = json!({"id":5,"number":4,"html_url":"url","user":{"login":"Tester"},"title":"Issue","body":"body"});
    for invalid in [
        json!({"user":{"login":"other"}}),
        json!({"user":{"login":42}}),
        json!({"id":0}),
        json!({"html_url":" "}),
        json!({"number":null}),
        json!({"number":0}),
    ] {
        let mut reply = receipt.clone();
        reply
            .as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        let api = Fixture::with(vec![reply]);
        assert_eq!(
            submit(&api, "issue.create", &input).unwrap_err().code,
            "github_write_unconfirmed"
        );
        assert_eq!(api.writes(), 1);
    }
    let api = Fixture::with(vec![receipt]);
    assert_eq!(submit(&api, "issue.create", &input).unwrap()["number"], 4);
    let comment = json!({"repository":"org/repo","account":"tester","number":4,"body":"body"});
    for number in [json!(null), json!(0), json!(999)] {
        let api = Fixture::with(vec![
            json!({"id":8,"number":number,"html_url":"url","user":{"login":"tester"},"body":"body"}),
        ]);
        assert_eq!(
            submit(&api, "comment", &comment).unwrap_err().code,
            "github_write_unconfirmed"
        );
        assert_eq!(api.writes(), 1);
    }
    let api = Fixture::with(vec![
        json!({"id":8,"html_url":"url","user":{"login":"Tester"},"body":"body"}),
    ]);
    assert_eq!(submit(&api, "comment", &comment).unwrap()["number"], 4);
}
