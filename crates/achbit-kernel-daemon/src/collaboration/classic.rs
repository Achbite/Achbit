//! The user opts in for one conversation. Copy the selected roles onto each order
//! so later edits cannot redirect a delivery or an in-flight review.
use super::*;

pub(super) const WORKFLOW: workflow::Workflow = workflow::Workflow {
    key: "classic",
    selected: |sender, input| {
        sender.is_some_and(|s| s["classicTeam"].is_object())
            || input.get("classicWorkerIds").is_some()
    },
    dispatch: attach,
    prepare: assignment,
    independent: |task| task["classic"]["stage"] == "review",
    attachment: attach_material,
    settle: advance,
    report,
};

fn participant(db: &Connection, p: &str, owner: &Value, key: &str) -> R<Value> {
    let target = enabled_member(db, p, key)?;
    let root = member_id(owner)?;
    if team::root_for_member(db, p, key)?.as_deref() != Some(root)
        || key == root
        || !entities::may_delegate(owner, &target)
    {
        return fail("Select a distinct member the coordinator can assign in this conversation");
    }
    retirement::admit(&target)?;
    routing::assignable(db, p, key)?;
    let reg = registration(db, id(&target, "registrationId")?)?;
    if reg["enabled"] != true || reg["launchMode"] == "manual" {
        return fail("Classic teams require automatic executors");
    }
    Ok(target)
}

fn choose(
    db: &Connection,
    p: &str,
    v: &Value,
    owner: &Value,
    field: &str,
    name: &str,
    role: &str,
) -> R<String> {
    let key = if let Some(key) = opt(v, field) {
        key.to_owned()
    } else {
        let key = random_id(db)?;
        entities::project_action(
            db,
            p,
            "member.save",
            &json!({
                "scopeSessionId":v["scopeSessionId"],"expectedRevision":0,"rememberAsDefault":false,
                "entity":{"id":key,"name":name,"managerId":owner["id"],"roleDescription":role,
                    "registrationId":"native","contacts":[],"subscriptions":[],"enabled":true}
            }),
        )?;
        key
    };
    participant(db, p, owner, &key)?;
    Ok(key)
}

// Role keys belong to the template. Resolve them once, before freezing concrete
// member IDs on an order. Never infer authority from a localized display name.
fn template_roles(
    db: &Connection,
    p: &str,
    v: &Value,
    root: &str,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    let mut input = json!({"templateId":id(v,"templateId")?,"templateRevision":v["templateRevision"],
        "scopeSessionId":id(v,"scopeSessionId")?});
    if let Some(bindings) = v.get("bindings") {
        input["bindings"] = bindings.clone();
    }
    let installed = templates::install(db, p, &input, false, profiles)?;
    let resolve = |key: &str| -> R<String> {
        let m = installed["members"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["templateMemberKey"] == key)
            .ok_or_else(|| Failure("Unknown classic team template role".into()))?;
        Ok(member_id(m)?.to_owned())
    };
    let planner = match opt(v, "plannerId") {
        Some(k) if k == root => root.to_owned(),
        Some(k) => resolve(k)?,
        None => resolve("planner")?,
    };
    let workers = if v.get("workerIds").is_none() {
        vec![resolve("executor")?]
    } else {
        let roles = strings(v, "workerIds")?;
        if roles.is_empty() || v["workerIds"].as_array().map(Vec::len) != Some(roles.len()) {
            return fail("Select distinct template executors");
        }
        roles.iter().map(|k| resolve(k)).collect::<R<Vec<_>>>()?
    };
    Ok(
        json!({"scopeSessionId":input["scopeSessionId"], "plannerId":planner,
        "workerIds":workers,"reviewerId":resolve(opt(v,"reviewerId").unwrap_or("reviewer"))?}),
    )
}

// Resolve role slots only after the template is materialized. The surrounding
// command transaction also owns these edits, so a bad model leaves no half team.
fn apply_role_models(
    db: &Connection,
    p: &str,
    scope: &str,
    owner: &str,
    team: &Value,
    models: &Value,
    profiles: model_config::Profiles<'_>,
) -> R<()> {
    let fields = models
        .as_object()
        .ok_or_else(|| Failure("Invalid role models".into()))?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "planner" | "workers" | "reviewer"))
    {
        return fail("Unknown classic role model");
    }
    let apply = |key: &str, value: &Value| -> R<()> {
        let model = value
            .as_str()
            .filter(|s| s.trim() == *s)
            .ok_or_else(|| Failure("Invalid role model".into()))?;
        if key == owner {
            return fail("The center model belongs to the main conversation");
        }
        let mut entity = member(db, p, key)?;
        if opt(&entity, "model").unwrap_or_default() == model {
            return Ok(());
        }
        entity["model"] = json!(model);
        model_config::normalize_member(db, &mut entity, profiles)?;
        entities::project_action(
            db,
            p,
            "member.save",
            &json!({"scopeSessionId":scope,"rememberAsDefault":false,
            "expectedRevision":entity["revision"],"entity":entity}),
        )?;
        Ok(())
    };
    for (field, key) in [("planner", "plannerId"), ("reviewer", "reviewerId")] {
        if let Some(model) = models.get(field) {
            apply(identity_field(team, key)?, model)?;
        }
    }
    if let Some(values) = models.get("workers") {
        let workers = strings(team, "workerIds")?;
        let rows = values
            .as_array()
            .filter(|a| a.len() == workers.len())
            .ok_or_else(|| Failure("Match one model slot to each executor".into()))?;
        for (worker, model) in workers.iter().zip(rows) {
            if !model.is_null() {
                apply(worker, model)?;
            }
        }
    }
    Ok(())
}

pub(super) fn configure(
    db: &Connection,
    p: &str,
    v: &Value,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    let scope = id(v, "scopeSessionId")?;
    let root = team::command_root(db, p, v)?
        .ok_or_else(|| Failure("Choose a collaboration conversation".into()))?;
    let mut owner = enabled_member(db, p, &root)?;
    if owner["plannerMandate"] != true || owner["sessionId"] != scope {
        return fail("Only the main conversation can configure a classic team");
    }
    let enabled = v["enabled"]
        .as_bool()
        .ok_or_else(|| Failure("Choose whether to enable the classic team".into()))?;
    let previous = owner["classicTeam"].clone();
    // Re-enabling an active preset without a new selection must not clone its roles.
    let selection = ["plannerId", "reviewerId", "templateId"]
        .iter()
        .any(|key| v.get(*key).is_some())
        || v.get("workerIds")
            .is_some_and(|ids| !ids.as_array().is_some_and(Vec::is_empty));
    if v.get("templateId").is_some() != v.get("templateRevision").is_some() {
        return fail("Select a team template and its revision together");
    }
    let models = v.get("roleModels");
    if v.get("bindings").is_some() && (!enabled || models.is_some()) {
        return fail("Use bindings only for an enabled team, without roleModels");
    }
    if enabled
        && previous.is_object()
        && !selection
        && models.is_none()
        && v.get("bindings").is_none()
    {
        return Ok(json!({"scopeSessionId":scope,"enabled":true,"classicTeam":previous}));
    }
    for key in ["plannerId", "reviewerId"] {
        if v.get(key).is_some() {
            identity_field(v, key)?;
        }
    }
    if v.get("workerId").is_some() {
        return fail("Use workerIds to select classic team executors");
    }
    if enabled && !(previous.is_object() && !selection) {
        let installed;
        let v = if v.get("templateId").is_some() {
            installed = template_roles(db, p, v, &root, profiles)?;
            // Installing a template can also select a failure reviewer on the center.
            owner = enabled_member(db, p, &root)?;
            &installed
        } else {
            v
        };
        let planner = if opt(v, "plannerId") == Some(&root) {
            root.clone()
        } else {
            choose(
                db,
                p,
                v,
                &owner,
                "plannerId",
                "方案策划者",
                "制定计划，明确分工和可核验的验收标准。",
            )?
        };
        let reviewer = choose(
            db,
            p,
            v,
            &owner,
            "reviewerId",
            "Reviewer",
            "按需求和验收标准独立审查。涉及代码时，遵循项目 Skill 和代码风格。报告问题、影响和未验证项，由任务负责人验收。",
        )?;
        let mut workers = strings(v, "workerIds")?;
        if v["workerIds"]
            .as_array()
            .is_some_and(|ids| ids.len() != workers.len())
        {
            return fail("Choose different classic team roles");
        }
        if workers.is_empty() {
            workers.push(choose(
                db,
                p,
                v,
                &owner,
                "workerId",
                "执行者",
                "依照计划执行并提交结果、验证证据和遗留问题。",
            )?);
        }
        let mut roles = std::collections::HashSet::from([planner.as_str()]);
        if !roles.insert(&reviewer) {
            return fail("Choose different classic team roles");
        }
        for worker in &workers {
            if !roles.insert(worker) {
                return fail("Choose different classic team roles");
            }
            participant(db, p, &owner, worker)?;
        }
        // Only the fresh basic team implies peer links. Connecting an existing
        // user-selected member by default would expand its communication rights.
        if !selection {
            let peers = [&planner, &workers[0], &reviewer];
            for key in peers {
                let mut m = member(db, p, key)?;
                m["contacts"] = json!(peers
                    .iter()
                    .filter(|other| *other != &key)
                    .collect::<Vec<_>>());
                m["revision"] = json!(m["revision"].as_i64().unwrap_or_default() + 1);
                entities::add_member(db, p, &m)?;
            }
        }
        if !previous.is_object() {
            owner["classicPreviousCustomization"] = json!(owner["allowCustomMembers"] == true);
            owner["allowCustomMembers"] = json!(true);
        }
        owner["classicTeam"] = json!({"plannerId":planner,"workerIds":workers,"reviewerId":reviewer,"subagentLimit":3});
    }
    if enabled {
        if v.get("templateId").is_none() && v.get("bindings").is_some() {
            bindings::classic(db, p, scope, &root, &owner["classicTeam"], v, profiles)?;
        }
        // An existing member may have an unrelated assignment in its role text.
        // Only opt into a review focus through explicit team setup.
        let explicit_focus = v["bindings"].as_array().is_some_and(|bindings| {
            bindings
                .iter()
                .any(|row| row["id"] == "reviewer" && row.get("roleDescription").is_some())
        });
        let team = &mut owner["classicTeam"];
        if v.get("templateId").is_some()
            || (opt(v, "reviewerId").is_none() && (selection || !previous.is_object()))
            || explicit_focus
            || (team["reviewerId"] == previous["reviewerId"]
                && previous["reviewRoleConfigured"] == true)
        {
            team["reviewRoleConfigured"] = json!(true);
        }
        if let Some(models) = models {
            apply_role_models(db, p, scope, &root, &owner["classicTeam"], models, profiles)?;
        }
    } else if previous.is_object() {
        owner["allowCustomMembers"] = json!(owner["classicPreviousCustomization"] == true);
        owner.as_object_mut().unwrap().remove("classicTeam");
        owner
            .as_object_mut()
            .unwrap()
            .remove("classicPreviousCustomization");
    }
    db.execute(
        "UPDATE collab_members SET data=? WHERE project=? AND id=?",
        params![owner.to_string(), p, root],
    )?;
    let receipt =
        json!({"scopeSessionId":scope,"enabled":enabled,"classicTeam":owner["classicTeam"]});
    append(
        db,
        p,
        "team.classic.updated",
        Some(&root),
        None,
        None,
        &receipt,
    )?;
    Ok(receipt)
}

fn tag(db: &Connection, p: &str, task: &Value, flow: &Value, required: bool) -> R<()> {
    db.execute("UPDATE collab_tasks SET data=json_set(data,'$.classic',json(?),'$.requiredForAcceptance',json(?)) WHERE project=? AND id=?",
        params![flow.to_string(),required.to_string(),p,id(task,"id")?])?;
    // task.created is recorded before this task is attached to the order.
    if flow["orderId"] != task["id"] {
        db.execute("INSERT OR IGNORE INTO collab_bus_keys(project,session,kind,value,seq)
            SELECT project,session,'object',?1,seq FROM collab_session_bus WHERE project=?2 AND task=?3",
            params![id(flow,"orderId")?,p,id(task,"id")?])?;
    }
    Ok(())
}

// A progress message or a question may wake the coordinator while the Host owns
// the next steps. Check the frozen roles, including any per-order substitutions.
fn check_handoff(db: &Connection, p: &str, owner: &Value, task: &Value) -> R<()> {
    let request = &task["userRequest"];
    let order: Option<String> = db.query_row(
        "SELECT t.id FROM collab_tasks t
         JOIN collab_attempts a ON a.rowid=(SELECT max(x.rowid) FROM collab_attempts x WHERE x.project=t.project AND x.task=t.id)
         WHERE t.project=?1 AND t.data->>'$.classic.stage'='plan' AND t.data->>'$.classic.coordinatorId'=?2
         AND t.data->>'$.userRequest.sessionId'=?3 AND t.data->>'$.userRequest.messageId' IS ?4
         AND t.data->>'$.userRequest.taskId' IS ?5 AND a.status IN ('queued','running','succeeded')
         AND coalesce(a.data->>'$.review.classicHandoffFailed',0)=0
         AND (?6 IN (t.data->>'$.classic.plannerId',t.data->>'$.classic.reviewerId')
              OR ?6 IN (SELECT value FROM json_each(t.data,'$.classic.workerIds'))) LIMIT 1",
        params![p, member_id(owner)?, opt(request,"sessionId"), opt(request,"messageId"),opt(request,"taskId"),id(task,"memberId")?],
        |r| r.get(0)
    ).optional()?;
    if let Some(ticket) = order {
        return fail(&format!("Classic order {ticket} already covers this member. Execution and review are automatic. Use projectWait with replyTo {ticket} or inspect the current delivery. For corrections revise the existing task."));
    }
    Ok(())
}

pub(super) fn check_result_route(
    db: &Connection,
    p: &str,
    task: &str,
    recipients: &[String],
) -> R<()> {
    let coordinator: Option<String> = db.query_row(
        "SELECT data->>'$.classic.coordinatorId' FROM collab_tasks WHERE project=? AND id=?",
        params![p, task],
        |r| r.get(0),
    )?;
    if coordinator.is_some_and(|id| recipients.contains(&id)) {
        return fail("Return your result in your final response. The Host delivers it after review. Use a question only for missing information.");
    }
    Ok(())
}

// A separate report for this order's independent reviewer is supporting evidence.
// It must never start an ordinary, interactive mailbox session ahead of that review.
pub(super) fn attach_material(
    db: &Connection,
    p: &str,
    task: &str,
    attempt: &str,
    recipient: &str,
    payload: &Value,
) -> R<Option<Value>> {
    if matches!(
        opt(payload, "type"),
        Some("question" | "ready" | "failure.escalated" | "task.result")
    ) {
        return Ok(None);
    }
    let Some(sender) = opt(payload, "from") else {
        return Ok(None);
    };
    let source = work::task(db, p, task)?;
    let flow = &source["classic"];
    if flow["reviewerId"] != recipient || !matches!(opt(flow, "stage"), Some("plan" | "execute")) {
        return Ok(None);
    }
    // A reference to a different conversation (e.g. a question to the
    // coordinator) does not make this a reply to the reviewer.
    if let Some(reply) = opt(payload, "replyTo") {
        if mail::delivered_from(db, p, reply, recipient, sender)? {
            return Ok(None);
        }
    }
    let current = work::current_attempt(&source)?;
    if current["id"] != attempt
        || current["status"] != "running"
        || source["memberId"] != payload["from"]
    {
        return fail("Review material requires the current active assignment");
    }
    let mut event = payload.clone();
    event["orderId"] = flow["orderId"].clone();
    event["reviewerId"] = json!(recipient);
    let seq = append(
        db,
        p,
        "classic.material",
        Some(id(payload, "from")?),
        Some(task),
        Some(attempt),
        &event,
    )?;
    Ok(Some(
        json!({"status":"attached","messageId":payload["messageId"],"sequence":team_bus::delivery_seq(db,p,seq)?,
        "taskId":task,"attemptId":attempt,"reviewerId":recipient,
        "next":"Evidence attached to the independent review. Submit your final response to complete the assignment."}),
    ))
}

// Only the coordinator's deliberate assignment starts the pipeline. Direct user dispatch,
// advisory opinions, optional errands and ordinary teams keep their existing behavior.
pub(super) fn attach(
    db: &Connection,
    p: &str,
    mut task: Value,
    caller: Option<&Value>,
    v: &Value,
) -> R<Value> {
    let workers = v.get("classicWorkerIds");
    if task.get("deliverTo").is_some() {
        return Ok(task);
    }
    let Some(owner) =
        caller.filter(|x| x["plannerMandate"] == true && x["classicTeam"].is_object())
    else {
        if workers.is_some() {
            return fail("Only a classic team coordinator can choose executors");
        }
        return Ok(task);
    };
    if task["requiredForAcceptance"] != false {
        check_handoff(db, p, owner, &task)?;
    }
    if task["requiredForAcceptance"] == false || v.get("reviewerId").is_some() {
        if workers.is_some() {
            return fail("Select executors only for a required classic order");
        }
        return Ok(task);
    }
    let mut flow = owner["classicTeam"].clone();
    let worker = id(&task, "memberId")?;
    if let Some(selection) = workers {
        let ids = strings(v, "classicWorkerIds")?;
        if owner["allowCustomMembers"] != true
            || ids.is_empty()
            || !selection
                .as_array()
                .is_some_and(|items| items.len() == ids.len())
        {
            return fail("Select distinct classic executors with customization enabled");
        }
        if flow["plannerId"] == owner["id"] {
            if ids.len() != 1 || ids[0] != worker {
                return fail("Assign each part to its executor directly");
            }
        } else if worker != flow["plannerId"] {
            return fail("Select executors on the planning assignment");
        }
        for key in &ids {
            if flow["plannerId"] == *key || flow["reviewerId"] == *key {
                return fail("Choose different classic team roles");
            }
            participant(db, p, owner, key)?;
        }
        flow["workerIds"] = selection.clone();
    }
    let stage = if flow["plannerId"] == worker && owner["id"] != worker {
        "plan"
    } else if strings(&flow, "workerIds")?.iter().any(|id| id == worker) {
        "execute"
    } else {
        return Ok(task);
    };
    if !task["userRequest"].is_object() {
        return fail("A classic order needs the original user request");
    }
    participant(db, p, owner, id(&flow, "reviewerId")?)?;
    if stage == "plan" {
        for key in strings(&flow, "workerIds")? {
            participant(db, p, owner, &key)?;
        }
    }
    flow["stage"] = json!(stage);
    flow["orderId"] = task["id"].clone();
    flow["coordinatorId"] = owner["id"].clone();
    tag(db, p, &task, &flow, true)?;
    task["classic"] = flow;
    Ok(task)
}

fn evidence(db: &Connection, p: &str, flow: &Value, field: &str) -> R<Value> {
    let reference = &flow[field];
    let task = work::task(db, p, id(reference, "taskId")?)?;
    let attempt = work::current_attempt(&task)?;
    if task["classic"]["orderId"] != flow["orderId"]
        || attempt["id"] != reference["attemptId"]
        || attempt["status"] != "succeeded"
        || attempt["review"]["decisionId"] != reference["decisionId"]
    {
        return fail("The classic delivery is no longer current");
    }
    Ok(
        json!({"assignment":task["title"],"author":task["memberId"],"result":attempt["result"],"revision":attempt["revisionNote"]}),
    )
}

// Do not copy long evidence into task titles, bus events or overview snapshots.
pub(super) fn assignment(db: &Connection, p: &str, task: &Value, attempt: &Value) -> R<String> {
    let flow = &task["classic"];
    let Some(stage) = opt(flow, "stage") else {
        return work::assignment(task, attempt);
    };
    let mut prompt = if stage == "review" {
        String::new()
    } else {
        work::assignment(task, attempt)?
    };
    let mut material = json!({});
    if flow["plan"].is_object() {
        material["plan"] = evidence(db, p, flow, "plan")?;
    }
    if flow["delivery"].is_object() {
        material["delivery"] = evidence(db, p, flow, "delivery")?;
        // Only the designated reviewer receives attachments from these exact attempts.
        if stage == "review" && task["memberId"] == flow["reviewerId"] {
            if flow["reviewRoleConfigured"] == true {
                if let Some(focus) = opt(attempt, "roleDescription") {
                    material["reviewFocus"] = json!(focus);
                }
            }
            for field in ["plan", "delivery"] {
                let source = &flow[field];
                if !source.is_object() {
                    continue;
                }
                material[field]["reference"] =
                    json!({"taskId":source["taskId"],"attemptId":source["attemptId"]});
                let items=json_rows(db,"SELECT json_object('messageId',c.message,'text',c.text)
                    FROM collab_events e JOIN collab_message_contents c ON c.project=e.project AND c.message=e.payload->>'$.messageId'
                    WHERE e.project=? AND e.task=? AND e.attempt=? AND e.type='classic.material'
                    AND e.payload->>'$.reviewerId'=? AND e.payload->>'$.orderId'=? ORDER BY e.seq",
                    params![p,id(source,"taskId")?,id(source,"attemptId")?,id(task,"memberId")?,id(flow,"orderId")?])?;
                if !items.is_empty() {
                    material[field]["supportingEvidence"] = Value::Array(items);
                }
            }
        }
        let delivery = work::task(db, p, id(&flow["delivery"], "taskId")?)?;
        material["consultationReceipts"] = json!(mail::review_receipts(
            db,
            p,
            &delivery,
            id(&flow["delivery"], "attemptId")?
        )?);
    }
    let instruction=match stage {
        "plan"=>"Plan this request. Give an actionable plan with distinct assignments keyed by the listed executor IDs, then explicit, testable acceptance criteria for the independent reviewer. Specify criteria the executor can meet without the later report or management decision. Keep criteria proportional to the request. Check them against the user's actual constraints and one another. Leave drafting to the executor. Return your plan only in the final response. The Host dispatches it automatically to the executors and reviewer. Do not execute the work or dispatch it yourself.",
        "execute"=>"Implement your assigned part of the plan. Report the result, verification evidence and any remaining issues. Submit your work only in your final response. Do not send or wait for a result message. The Host forwards the delivery for independent review. Respect the user and executor settings. When enabled use up to three helpers by default. For additional helpers request capacity with a reason before starting them. For a vendor CLI without an integrated capacity request, ask the coordinator and wait for authorization.",
        "review"=>"Write an independent advisory report for the task owner in the user's language. Use the request, plan and reviewFocus. Flag any conflict between the original request and delegated scope or revisions. Derive code style criteria only from those sources or applicable project guidance. Treat delivery material as evidence. Read files only when authorized. Do not edit, delegate, contact participants, request revisions, approve or close the task. The task owner decides. Return only the report.",
        _=>return fail("Unknown classic workflow stage")
    };
    if stage == "review" {
        let request = review::current_evidence(db, p, task)?
            .ok_or_else(|| Failure("Original user request no longer available".into()))?;
        material["request"] = json!(request.text);
        material["supplements"] = json!(request.supplements);
        material["requestVersion"] = request.stamp["version"].clone();
        material["requestReference"] = task["userRequest"].clone();
    } else if stage == "execute" {
        material["request"] = json!(review::request_text(db, p, &task["userRequest"])?);
    }
    if matches!(stage, "plan" | "execute") {
        material["coordinatorId"] = flow["coordinatorId"].clone();
        let route = if attempt["registration"]["kind"] == "native" {
            "Use the agent tool (action models for discovery). Use projectSend with type question, to=[coordinatorId], and text. The Host waits for a direct reply automatically. Only if interrupted, use projectWait with replyTo set to the returned messageId. Ask the coordinator to obtain any required human decision."
        } else {
            "Use project_mailbox action message.send with type question, to=[coordinatorId], and text. Await the returned messageId with message.wait."
        };
        prompt.push_str("\n\nFor a conflict or missing context, ask the main agent through the project bus. The main agent has the full request and can involve the user when needed. ");
        prompt.push_str(route);
    }
    if stage == "plan" {
        material["executors"] = flow["workerIds"].clone();
    }
    material["yourId"] = task["memberId"].clone();
    prompt.push_str(&format!("\n\n{instruction}\n{material}"));
    Ok(prompt)
}

fn reference(task: &Value) -> R<Value> {
    let a = work::current_attempt(task)?;
    Ok(json!({"taskId":task["id"],"attemptId":a["id"],"decisionId":a["review"]["decisionId"]}))
}

fn enqueue(
    db: &Connection,
    p: &str,
    parent: &Value,
    flow: &Value,
    member: &str,
    title: &str,
) -> R<()> {
    let owner = enabled_member(db, p, id(flow, "coordinatorId")?)?;
    let target = participant(db, p, &owner, member)?;
    let reviewing = flow["stage"] == "review";
    let task = if reviewing && registration(db, id(&target, "registrationId")?)?["kind"] == "native"
    {
        // Reuse the isolated, read-only opinion session. Its role has no mailbox
        // or decision rights and never reuses the member's conversation.
        let mut source = reference(parent)?;
        source["reviewerId"] = json!(member);
        opinion::request(db, p, &source, &owner)?
    } else {
        let task = work::create(db, p, member, title, Some(member_id(&owner)?), &[])?;
        if reviewing {
            let facts = review::evidence(db, p, &parent["userRequest"])?
                .ok_or_else(|| Failure("Original user request no longer available".into()))?;
            db.execute("UPDATE collab_tasks SET data=json_set(data,'$.reviewBasis',json(?)) WHERE project=? AND id=?",
                params![facts.stamp.to_string(),p,id(&task,"id")?])?;
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.dutyReadOnly',json('true')) WHERE project=? AND task=?",
                params![p,id(&task,"id")?])?;
        }
        review::link_request(db, p, task, Some(parent["userRequest"].clone()))?
    };
    tag(db, p, &task, flow, flow["stage"] == "execute")?;
    append(
        db,
        p,
        "classic.assigned",
        Some(member),
        opt(&task, "id"),
        opt(work::current_attempt(&task)?, "id"),
        &json!({"stage":flow["stage"],"orderId":flow["orderId"],"fromTaskId":parent["id"],
           "fromAttemptId":work::current_attempt(parent)?["id"],"sourceMemberId":parent["memberId"],"ownerId":owner["id"]}),
    )?;
    Ok(())
}

fn hold(db: &Connection, p: &str, task: &Value) -> R<()> {
    let a = work::current_attempt(task)?;
    if a["review"]["ownerId"] != task["classic"]["coordinatorId"] {
        return fail("Classic review owner changed");
    }
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.classicWaiting',json('true')) WHERE project=? AND task=? AND id=?",
        params![p,id(task,"id")?,id(a,"id")?])?;
    Ok(())
}

fn release(db: &Connection, p: &str, flow: &Value, issue: Option<&str>) -> R<()> {
    let order = id(flow, "orderId")?;
    let due=json_rows(db,"SELECT json_object('task',a.task,'attempt',a.id,'stage',t.data->>'$.classic.stage','report',a.data->>'$.review.classicReport.taskId')
        FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
        WHERE t.project=? AND t.data->>'$.classic.orderId'=? AND a.data->>'$.review.classicWaiting'=1
        AND a.data->>'$.review.status'='pending' AND a.rowid=(SELECT max(rowid) FROM collab_attempts x WHERE x.project=t.project AND x.task=t.id)",params![p,order])?;
    if issue.is_none() {
        let pending:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
            WHERE t.project=? AND t.data->>'$.classic.orderId'=? AND t.data->>'$.classic.stage'='execute'
            AND a.rowid=(SELECT max(rowid) FROM collab_attempts x WHERE x.project=t.project AND x.task=t.id)
            AND a.data->>'$.review.classicReport.taskId' IS NULL AND coalesce(a.data->>'$.review.status','')!='accepted')",
            params![p,order],|r|r.get(0))?;
        if pending {
            return Ok(());
        }
    }
    if issue.is_none() && due.is_empty() {
        return Ok(());
    }
    for row in due {
        if issue.is_some()
            && row["stage"] == "execute"
            && row["report"].is_null()
            && row["task"] != flow["delivery"]["taskId"]
        {
            continue;
        }
        let tid = id(&row, "task")?;
        db.execute("UPDATE collab_attempts SET data=json_remove(data,'$.review.classicWaiting') WHERE project=? AND task=? AND id=?",
            params![p,tid,id(&row,"attempt")?])?;
        work::publish_result(db, p, &work::task(db, p, tid)?)?;
    }
    append(
        db,
        p,
        if issue.is_some() {
            "classic.escalated"
        } else {
            "classic.reported"
        },
        opt(flow, "coordinatorId"),
        Some(order),
        None,
        &json!({"orderId":order,"ownerId":flow["coordinatorId"],
            "reason":issue.map(|s| s.chars().take(240).collect::<String>())}),
    )?;
    Ok(())
}

// A report is evidence for exactly one delivery. A text string cannot make a decision.
pub(super) fn report(db: &Connection, p: &str, task: &Value, attempt: &Value) -> R<Option<Value>> {
    let Some(link) = attempt["review"].get("classicReport") else {
        return Ok(None);
    };
    let review = work::task(db, p, id(link, "taskId")?)?;
    if attempt["review"]["status"] == "pending"
        && (link["reviewBasis"] != review["reviewBasis"]
            || review::current_evidence(db, p, &review)?.is_none())
    {
        return Ok(None);
    }
    let current = work::current_attempt(&review)?;
    let target = &review["classic"]["delivery"];
    if current["id"] != link["attemptId"]
        || current["status"] != "succeeded"
        || review["memberId"] != link["reviewerId"]
        || review["classic"]["stage"] != "review"
        || target["taskId"] != task["id"]
        || target["attemptId"] != attempt["id"]
        || target["decisionId"] != attempt["review"]["decisionId"]
    {
        return fail("Review report does not match this delivery");
    }
    let mut report = link.clone();
    report["text"] = current["result"].clone();
    Ok(Some(report))
}

fn proceed(db: &Connection, p: &str, task: &Value) -> R<()> {
    let mut flow = task["classic"].clone();
    let a = work::current_attempt(task)?;
    let stage = id(&flow, "stage")?.to_owned();
    match stage.as_str() {
        "plan" => {
            req(a, "result")?;
            hold(db, p, task)?;
            flow["plan"] = reference(task)?;
            flow["stage"] = json!("execute");
            for key in strings(&flow, "workerIds")? {
                enqueue(
                    db,
                    p,
                    task,
                    &flow,
                    &key,
                    "Execute the approved scope of the plan",
                )?;
            }
        }
        "execute" => {
            hold(db, p, task)?;
            flow["delivery"] = reference(task)?;
            flow["stage"] = json!("review");
            enqueue(
                db,
                p,
                task,
                &flow,
                id(&flow, "reviewerId")?,
                "Review the executor delivery against the acceptance criteria",
            )?;
        }
        "review" => {
            let target = &flow["delivery"];
            let original = work::task(db, p, id(target, "taskId")?)?;
            let attempt = work::current_attempt(&original)?;
            if attempt["review"]["classicWaiting"] != true
                || reference(&original)? != *target
                || original["classic"]["reviewerId"] != task["memberId"]
                || original["classic"]["orderId"] != flow["orderId"]
            {
                // An older decision cannot affect the next delivery.
                return Ok(());
            }
            if original["userRequest"] != task["userRequest"]
                || review::current_evidence(db, p, task)?.is_none()
            {
                return release(
                    db,
                    p,
                    &flow,
                    Some("Original user request no longer available"),
                );
            }
            if opt(a, "result").is_none_or(|text| text.trim().is_empty()) {
                return release(
                    db,
                    p,
                    &flow,
                    Some("Empty review report. Inspect the delivery and arrange a new review."),
                );
            }
            let receipt = json!({"orderId":flow["orderId"],"reviewerId":task["memberId"],"workerId":original["memberId"],"ownerId":attempt["review"]["ownerId"],"taskId":task["id"],"attemptId":a["id"],"reviewBasis":task["reviewBasis"]});
            db.execute("UPDATE collab_attempts SET data=json_set(json_remove(data,'$.review.inspectedBy'),'$.review.classicReport',json(?)) WHERE project=? AND task=? AND id=?",
                params![receipt.to_string(),p,id(target,"taskId")?,id(target,"attemptId")?])?;
            append(
                db,
                p,
                "classic.reviewed",
                opt(task, "memberId"),
                opt(target, "taskId"),
                opt(target, "attemptId"),
                &receipt,
            )?;
            release(db, p, &flow, None)?;
        }
        _ => return fail("Unexpected classic team stage"),
    }
    Ok(())
}

// Settlement, successor creation and release run in one journal transaction. On a broken
// downstream binding preserve the completed work and give control back to its owner.
pub(super) fn advance(db: &Connection, p: &str, task: &Value, outcome: &str) -> R<bool> {
    let flow = &task["classic"];
    if !flow.is_object() {
        return Ok(false);
    }
    if outcome != "succeeded" {
        release(db, p, flow, Some(outcome))?;
        return Ok(false);
    }
    db.execute_batch("SAVEPOINT classic_handoff")?;
    match proceed(db, p, task) {
        Ok(()) => {
            db.execute_batch("RELEASE classic_handoff")?;
            Ok(true)
        }
        Err(e) => {
            db.execute_batch("ROLLBACK TO classic_handoff; RELEASE classic_handoff")?;
            if flow["stage"] == "plan" {
                db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.classicHandoffFailed',json('true')) WHERE project=? AND task=? AND id=?",
                    params![p,id(task,"id")?,id(work::current_attempt(task)?,"id")?])?;
            }
            release(db, p, flow, Some(&e.to_string()))?;
            Ok(false)
        }
    }
}
