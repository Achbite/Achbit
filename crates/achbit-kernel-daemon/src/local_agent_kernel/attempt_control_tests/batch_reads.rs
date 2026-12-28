use super::*;

fn fixture() -> (LocalAgentKernel, LocalToolExecutionRequest) {
    let (kernel, request, _) = kernel_with_request(
        Arc::new(CurrentWorkspace(WorkspaceAccess::SessionWorkdir(
            "session:reject".into(),
        ))),
        "plugin.search",
        json!({"query":"browser"}),
    );
    (kernel, request)
}

fn batch(
    kernel: &LocalAgentKernel,
    request: &LocalToolExecutionRequest,
    id: &str,
    inputs: &[Value],
) -> Vec<LocalToolExecutionRequest> {
    let mut calls = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let mut call = request.clone();
        call.call_id = format!("call:{id}-{index}");
        call.attempt_id = format!("attempt:{id}-{index}");
        call.request_id = format!("request:{id}-{index}");
        call.input = input.clone();
        // Deliberately supply a candidate even for mixed, paginated and changed inputs.
        if index > 0 {
            call.same_batch_read_of = Some(format!("call:{id}-0"));
        }
        if input.get("path").is_some() {
            call.tool_name = "fs.read".to_owned();
        }
        kernel.journal.append(&json!({
            "type":"tool.requested","sessionId":call.session_id,"runId":call.run_id,"callId":call.call_id,
            "payload":{"providerCallId":format!("native:{id}-{index}"),"attemptId":call.attempt_id,
                       "toolName":call.tool_name,"input":input}
        })).unwrap();
        calls.push(call);
    }
    kernel.journal.append(&json!({
        "type":"provider.turn.settled","sessionId":request.session_id,"runId":request.run_id,
        "payload":{"providerRequestId":format!("provider:{id}"),"providerRuntimeRef":"provider:test",
                   "purpose":"agent","outcome":"completed",
                   "orderedCallIds":calls.iter().map(|c| &c.call_id).collect::<Vec<_>>()}
    })).unwrap();
    calls
}

#[test]
fn duplicate_search_reuses_work_but_keeps_independent_admission_and_receipts() {
    let (kernel, request) = fixture();
    let input = request.input.clone();
    let calls = batch(
        &kernel,
        &request,
        "first",
        &[input.clone(), json!({"query":"skill"}), input.clone()],
    );
    let run =
        |call: &LocalToolExecutionRequest| kernel.execute(call.clone()).unwrap()["record"].clone();
    let first = run(&calls[0]);
    assert_eq!(first["outcome"], "completed");
    assert!(first["output"]["total"].as_u64().unwrap() > 0);
    assert_eq!(run(&calls[1])["timing"]["executor"]["coverage"], "measured");
    let mut stale = calls[2].clone();
    stale.tool_binding_ref = "binding:stale".to_owned();
    assert!(kernel.execute(stale).is_err());
    let second = run(&calls[2]);
    assert_eq!(second["timing"]["executor"]["coverage"], "notApplicable");
    assert_eq!(second["output"]["reusedFromCallId"], calls[0].call_id);
    assert_eq!(second["output"]["revision"], first["output"]["revision"]);
    assert_eq!(second["output"]["plugins"], first["output"]["plugins"]);
    assert_eq!(second["callId"], calls[2].call_id);
    assert_eq!(second["attemptId"], calls[2].attempt_id);
    assert_ne!(second["recordId"], first["recordId"]);
    assert_eq!(run(&calls[2]), second);
    let mut later = batch(&kernel, &request, "later", &[input]);
    later[0].same_batch_read_of = Some(calls[0].call_id.clone());
    assert_eq!(run(&later[0])["timing"]["executor"]["coverage"], "measured");
}

#[test]
fn empty_paged_mixed_or_changed_searches_execute_independently() {
    let (kernel, request) = fixture();
    let query = request.input.clone();
    let empty = json!({"query":"absolutelynoresults9999"});
    let paged = json!({"query":"browser","limit":1});
    for (index, inputs) in [
        vec![empty.clone(), empty],
        vec![paged.clone(), paged],
        vec![query.clone(), json!({"path":"x"}), query.clone()],
        vec![query.clone(), json!({"query":"BROWSER"})],
        vec![json!({}), json!({})],
    ]
    .iter()
    .enumerate()
    {
        let calls = batch(&kernel, &request, &format!("test{index}"), inputs);
        for call in calls.into_iter().filter(|c| c.tool_name == "plugin.search") {
            let record = &kernel.execute(call).unwrap()["record"];
            assert_eq!(record["timing"]["executor"]["coverage"], "measured");
            assert!(record["output"].get("reusedFromCallId").is_none());
        }
    }
}

#[test]
fn prior_call_must_match_committed_attempt_and_have_shareable_success() {
    let (kernel, request) = fixture();
    for variant in [
        "failed",
        "cancelled",
        "attempt",
        "domain",
        "authority",
        "setup",
        "missing",
        "wrong",
    ] {
        let mut calls = batch(
            &kernel,
            &request,
            variant,
            &[request.input.clone(), request.input.clone()],
        );
        let first = &calls[0];
        let page = json!({
            "revision":"catalog:sample", "plugins":[{"uri":"plugin://sample@local"}],
            "total":1, "nextOffset":null
        });
        let effect = kernel.prepare_tool(first).unwrap();
        let now = crate::now_text();
        let mut record = tool_record(
            first,
            &effect,
            json!({"decision":"allow","source":"localRead"}),
            &now,
            &now,
            "completed",
            Some(page),
            None,
        )
        .unwrap();
        record["timing"] =
            json!({"clockDomain":kernel.clock.domain, "executor":{"coverage":"measured"}});
        match variant {
            "failed" | "cancelled" => record["outcome"] = json!(variant),
            "attempt" => record["attemptId"] = json!("attempt:different"),
            "domain" => record["timing"]["clockDomain"] = json!("clock:other"),
            "authority" => {
                record["authority"] =
                    json!({"decision":"allow","source":"user","authorityId":"authority:other"})
            }
            "setup" => record["output"]["details"] = json!({"setup":{"tool":"plugin.enable"}}),
            "missing" => calls[1].same_batch_read_of = None,
            "wrong" => calls[1].same_batch_read_of = Some("call:other".into()),
            _ => unreachable!(),
        }
        kernel.records.insert(&record).unwrap();
        let reply = kernel.execute(calls.pop().unwrap()).unwrap();
        assert_eq!(
            reply["record"]["timing"]["executor"]["coverage"], "measured",
            "{variant}"
        );
        assert_ne!(reply["record"]["output"]["revision"], "catalog:sample");
    }
}
