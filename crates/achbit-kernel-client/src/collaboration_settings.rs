//! Host operator commands. The verb fixes the action and the permitted input fields.
use super::*;
use serde_json::Map;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollaborationSetting {
    DirectCreate,
    DirectSend,
    DirectRead,
    DirectStop,
    ListTemplates,
    SaveTemplate,
    DeleteTemplate,
    ApplyTemplate,
    ShowTeam,
    ResolveMember,
    Dispatch,
    QueryBus,
    SetCustomization,
    SetClassic,
    SetReviewer,
}

fn invalid(field: &str) -> KernelClientError {
    KernelClientError::Api(format!("Missing or invalid collaboration field: {field}"))
}

fn identifier(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty() && s.trim() == s)
}

fn check_fields(v: &Value, required: &[&str], optional: &[&str]) -> KernelClientResult<()> {
    let obj = v.as_object().ok_or_else(|| invalid("object"))?;
    for key in required {
        if !obj.contains_key(*key) {
            return Err(invalid(key));
        }
    }
    for (key, value) in obj {
        let field = key.as_str();
        if !required.contains(&field) && !optional.contains(&field) {
            return Err(invalid(field));
        }
        let valid = match field {
            "expectedRevision" | "afterSequence" => value.as_i64().is_some_and(|n| n >= 0),
            "limit" => value.as_u64().is_some_and(|n| (1..=256).contains(&n)),
            "beforeSequence" | "templateRevision" => value.as_i64().is_some_and(|n| n > 0),
            "enabled" | "canDelegate" | "canBroadcast" | "rememberAsDefault" => value.is_boolean(),
            "roleModels" => {
                check_fields(value, &[], &["planner", "workers", "reviewer"])?;
                true
            }
            "planner" | "reviewer" => value.as_str().is_some_and(|s| s.trim() == s),
            "workers" => value.as_array().is_some_and(|rows| {
                rows.iter()
                    .all(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim() == s))
            }),
            "reviewerId" => value.is_null() || identifier(value),
            "roleDescription" | "model" | "effort" => value.is_string(),
            "terms" | "workerIds" | "contacts" | "subscriptions" | "sendTypes" | "receiveTypes" => {
                value.as_array().is_some_and(|a| a.iter().all(identifier))
            }
            "entity" => {
                check_fields(
                    value,
                    &["id", "name", "members"],
                    &["failureReviewerRoleId"],
                )?;
                true
            }
            "bindings" => {
                let rows = value
                    .as_array()
                    .filter(|a| !a.is_empty() && a.len() <= 514)
                    .ok_or_else(|| invalid(field))?;
                let mut keys = std::collections::HashSet::new();
                for row in rows {
                    check_fields(
                        row,
                        &["id", "registrationId"],
                        &["roleDescription", "model", "effort"],
                    )?;
                    if !keys.insert(&row["id"]) {
                        return Err(invalid("duplicate role binding"));
                    }
                }
                true
            }
            "members" => {
                let members = value
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| invalid(field))?;
                for member in members {
                    check_fields(
                        member,
                        &["id", "name"],
                        &[
                            "registrationId",
                            "roleDescription",
                            "model",
                            "effort",
                            "managerId",
                            "contacts",
                            "subscriptions",
                            "sendTypes",
                            "receiveTypes",
                            "canDelegate",
                            "canBroadcast",
                        ],
                    )?;
                }
                true
            }
            "name" | "title" | "text" => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            "nativeSandbox" => value == "none",
            "detached" => value.as_bool() == Some(true),
            "dependsOn" => value.as_array().is_some_and(|a| a.iter().all(identifier)),
            _ => identifier(value),
        };
        if !valid {
            return Err(invalid(field));
        }
    }
    Ok(())
}

impl CollaborationSetting {
    fn prepare(self, mut input: Value) -> KernelClientResult<Value> {
        use CollaborationSetting::*;
        let (action, required, optional): (&str, &[&str], &[&str]) = match self {
            DirectCreate => (
                "direct.create",
                &["projectId", "registrationId", "requestId", "nativeSandbox"],
                &["title"],
            ),
            DirectSend => ("direct.send", &["sessionId", "requestId", "text"], &[]),
            DirectRead if input.get("detached").is_some() => ("direct.read", &["detached"], &[]),
            DirectRead if input.get("projectId").is_some() => ("direct.read", &["projectId"], &[]),
            DirectRead => ("direct.read", &["sessionId"], &["beforeTurnId"]),
            DirectStop => ("direct.stop", &["sessionId", "requestId", "turnId"], &[]),
            ListTemplates => ("template.list", &[], &[]),
            SaveTemplate => ("template.save", &["expectedRevision", "entity"], &[]),
            DeleteTemplate => (
                "template.delete",
                &["templateId", "expectedRevision", "requestId"],
                &[],
            ),
            ApplyTemplate => (
                "template.apply",
                &[
                    "projectId",
                    "scopeSessionId",
                    "templateId",
                    "templateRevision",
                    "requestId",
                ],
                &["managerId", "rememberAsDefault", "bindings"],
            ),
            ShowTeam => ("project.snapshot", &["projectId", "scopeSessionId"], &[]),
            ResolveMember => (
                "team.resolve",
                &["projectId", "scopeSessionId", "member"],
                &["deliverTo"],
            ),
            Dispatch => (
                "task.create",
                &[
                    "projectId",
                    "scopeSessionId",
                    "requestId",
                    "member",
                    "title",
                ],
                &["deliverTo", "deliveryMode", "dependsOn"],
            ),
            QueryBus => (
                "bus.query",
                &["projectId", "scopeSessionId"],
                &[
                    "category",
                    "objectId",
                    "tag",
                    "messageType",
                    "terms",
                    "limit",
                    "afterSequence",
                    "beforeSequence",
                ],
            ),
            SetCustomization => (
                "team.setCustomizationPolicy",
                &["projectId", "scopeSessionId", "requestId", "enabled"],
                &[],
            ),
            SetClassic => (
                "team.setClassic",
                &["projectId", "scopeSessionId", "requestId", "enabled"],
                &[
                    "plannerId",
                    "workerIds",
                    "bindings",
                    "roleModels",
                    "reviewerId",
                    "templateId",
                    "templateRevision",
                ],
            ),
            SetReviewer => (
                "team.setFailureReviewer",
                &["projectId", "scopeSessionId", "requestId", "reviewerId"],
                &[],
            ),
        };
        check_fields(&input, required, optional)?;
        input["action"] = json!(action);
        Ok(input)
    }
}

fn configured_members(view: &Value) -> KernelClientResult<Value> {
    let members = view["members"]
        .as_array()
        .ok_or_else(|| invalid("members"))?;
    Ok(Value::Array(
        members
            .iter()
            .map(|member| {
                let mut fields = Map::new();
                for key in [
                    "classicTeam",
                    "id",
                    "name",
                    "enabled",
                    "registrationId",
                    "templateId",
                    "templateMemberKey",
                    "templateRevision",
                    "templateModel",
                    "templateEffort",
                    "roleDescription",
                    "subscriptions",
                    "canDelegate",
                    "canBroadcast",
                    "sendTypes",
                    "receiveTypes",
                    "model",
                    "effort",
                    "managerId",
                    "contacts",
                    "plannerMandate",
                    "failureReviewerId",
                    "failureReviewerSource",
                    "revision",
                ] {
                    if let Some(value) = member.get(key) {
                        fields.insert(key.into(), value.clone());
                    }
                }
                Value::Object(fields)
            })
            .collect(),
    ))
}

// A project snapshot also includes messages, tool output and pending questions.
// A settings read should not print those into the invoking conversation.
fn team_settings(view: Value) -> KernelClientResult<Value> {
    let mut result = Map::new();
    for key in [
        "projectId",
        "scopeSessionId",
        "allowCustomMembers",
        "failureReviewerCandidates",
    ] {
        result.insert(
            key.into(),
            view.get(key).ok_or_else(|| invalid(key))?.clone(),
        );
    }
    result.insert("members".into(), configured_members(&view)?);
    for key in ["teamRoutes", "teamRelations"] {
        if let Some(edges) = view.get(key) {
            result.insert(key.into(), edges.clone());
        }
    }
    Ok(Value::Object(result))
}

impl HttpKernelClient {
    pub(super) async fn collaboration_request<T: DeserializeOwned>(
        &self,
        body: &Value,
    ) -> KernelClientResult<T> {
        let response = self
            .http
            .post(self.url("/api/conversation/collaboration"))
            .json(body)
            .send()
            .await?;
        if let Err(status_error) = response.error_for_status_ref() {
            if let Ok(envelope) = response.json::<Value>().await {
                api_data(envelope)?;
            }
            return Err(status_error.into());
        }
        decode_api_data(response.json().await?)
    }

    pub async fn collaboration_setting(
        &self,
        operation: CollaborationSetting,
        input: Value,
    ) -> KernelClientResult<Value> {
        let body = operation.prepare(input)?;
        let result: Value = self.collaboration_request(&body).await?;
        // Registration arguments and workspace evidence belong to the executing session.
        if operation == CollaborationSetting::ApplyTemplate {
            return Ok(json!({"members":configured_members(&result)?}));
        }
        if operation == CollaborationSetting::Dispatch {
            let first = result["attempts"]
                .as_array()
                .and_then(|rows| rows.first())
                .ok_or_else(|| invalid("attempts"))?;
            let mut receipt = json!({"taskId":result["id"],"attemptId":first["id"],"memberId":result["memberId"],
                "deliverTo":result["deliverTo"],"status":result["status"]});
            if let Some(mode) = result.get("deliveryMode") {
                receipt["deliveryMode"] = mode.clone();
            }
            return Ok(receipt);
        }
        if operation == CollaborationSetting::ShowTeam {
            if result["projectId"] != body["projectId"]
                || result["scopeSessionId"] != body["scopeSessionId"]
            {
                return Err(invalid("scopeSessionId"));
            }
            return team_settings(result);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_chat_preserves_explicit_targets_and_rejects_extra_authority() {
        use CollaborationSetting::*;
        let create = json!({"projectId":"p","registrationId":"local","requestId":"new",
            "nativeSandbox":"none"});
        for (operation, action, input) in [
            (DirectCreate, "direct.create", create.clone()),
            (
                DirectSend,
                "direct.send",
                json!({"sessionId":"s","requestId":"send","text":"  raw\n正文  "}),
            ),
            (DirectRead, "direct.read", json!({"projectId":"p"})),
            (DirectRead, "direct.read", json!({"sessionId":"s"})),
            (DirectRead, "direct.read", json!({"detached":true})),
            (
                DirectStop,
                "direct.stop",
                json!({"sessionId":"s","requestId":"stop","turnId":"t"}),
            ),
        ] {
            let mut expected = input.clone();
            expected["action"] = json!(action);
            assert_eq!(operation.prepare(input.clone()).unwrap(), expected);
            for key in input.as_object().unwrap().keys() {
                let mut missing = input.clone();
                missing.as_object_mut().unwrap().remove(key);
                assert!(operation.prepare(missing).is_err(), "{action} needs {key}");
                let mut blank = input.clone();
                blank[key] = json!("  ");
                assert!(operation.prepare(blank).is_err());
            }
            for (key, value) in [
                ("action", json!("task.create")),
                ("scopeSessionId", json!("other")),
                ("permissions", json!({"network":true})),
                ("networkAccess", json!(true)),
                ("from", json!("member")),
            ] {
                let mut injected = input.clone();
                injected[key] = value;
                assert!(
                    operation.prepare(injected).is_err(),
                    "{action} accepted {key}"
                );
            }
        }
        let mut titled = create;
        titled["title"] = json!("Review");
        assert_eq!(
            DirectCreate.prepare(titled.clone()).unwrap()["title"],
            "Review"
        );
        for value in [
            json!("unknown"),
            json!("managed"),
            json!(false),
            Value::Null,
        ] {
            titled["nativeSandbox"] = value;
            assert!(DirectCreate.prepare(titled.clone()).is_err());
        }
        assert!(DirectRead
            .prepare(json!({"sessionId":"s","projectId":"p"}))
            .is_err());
        assert_eq!(
            DirectRead
                .prepare(json!({"sessionId":"s","beforeTurnId":"earliest"}))
                .unwrap(),
            json!({"action":"direct.read","sessionId":"s","beforeTurnId":"earliest"})
        );
        for invalid in [
            json!({"sessionId":"s","beforeTurnId":""}),
            json!({"projectId":"p","beforeTurnId":"earliest"}),
            json!({"beforeTurnId":"earliest"}),
            json!({"detached":false}),
            json!({"detached":null}),
            json!({"detached":"true"}),
            json!({"detached":1}),
            json!({"detached":true,"sessionId":"s"}),
            json!({"detached":true,"projectId":"p"}),
            json!({"detached":true,"beforeTurnId":"earliest"}),
        ] {
            assert!(DirectRead.prepare(invalid).is_err());
        }
        assert!(DirectRead
            .prepare(json!({"sessionId":"s","requestId":"write"}))
            .is_err());
        assert!(DirectSend
            .prepare(
                json!({"sessionId":"s","requestId":"send","text":"hi","registrationId":"other"})
            )
            .is_err());
    }

    #[test]
    fn direct_dispatch_requires_a_scope_and_rejects_sender_spoofing() {
        use CollaborationSetting::*;
        let mut body =
            json!({"projectId":"p","scopeSessionId":"a","member":"Planner","deliverTo":"Writer"});
        assert_eq!(
            ResolveMember.prepare(body.clone()).unwrap()["action"],
            "team.resolve"
        );
        assert!(Dispatch.prepare(body.clone()).is_err());
        body["title"] = json!("Write a plan");
        body["requestId"] = json!("user");
        assert_eq!(
            Dispatch.prepare(body.clone()).unwrap()["action"],
            "task.create"
        );
        for key in [
            "from",
            "action",
            "sessionId",
            "reviewerId",
            "classicWorkerIds",
        ] {
            let mut invalid = body.clone();
            invalid[key] = json!("other");
            assert!(Dispatch.prepare(invalid).is_err());
        }
        body.as_object_mut().unwrap().remove("scopeSessionId");
        assert!(Dispatch.prepare(body).is_err());
    }

    #[test]
    fn portable_template_accepts_unbound_roles_and_rejects_authority_in_bindings() {
        use CollaborationSetting::*;
        let draft = json!({"expectedRevision":0,"entity":{"name":"Design","id":"t","members":[{"id":"plan","name":"Planner"}]}});
        assert!(SaveTemplate.prepare(draft).is_ok());
        let mut apply = json!({"projectId":"p","scopeSessionId":"s","templateId":"t","templateRevision":1,"requestId":"r",
            "bindings":[{"id":"plan","registrationId":"cli","roleDescription":""}]});
        assert!(ApplyTemplate.prepare(apply.clone()).is_ok());
        apply["bindings"][0]["canDelegate"] = json!(true);
        assert!(ApplyTemplate.prepare(apply).is_err());
    }

    #[test]
    fn bus_queries_are_scoped_bounded_and_read_only() {
        use CollaborationSetting::QueryBus;
        let query = json!({"projectId":"p","scopeSessionId":"s","terms":["review"],"limit":8,"category":"state","afterSequence":0});
        assert_eq!(
            QueryBus.prepare(query.clone()).unwrap()["action"],
            "bus.query"
        );
        assert!(QueryBus.prepare(json!({"projectId":"p"})).is_err());
        for (field, value) in [
            ("limit", json!(257)),
            ("terms", json!("secret")),
            ("requestId", json!("r")),
            ("action", json!("member.save")),
        ] {
            let mut invalid = query.clone();
            invalid[field] = value;
            assert!(QueryBus.prepare(invalid).is_err());
        }
    }

    #[test]
    fn templates_validate_outer_and_role_fields_before_host_calls() {
        use CollaborationSetting::*;
        let mut create = json!({"expectedRevision":0,"entity":{"id":"plan","name":"Planning","members":[
            {"id":"author","name":"Writer","registrationId":"codex","model":"preferred","effort":"max"}
        ]}});
        assert_eq!(
            SaveTemplate.prepare(create.clone()).unwrap()["action"],
            "template.save"
        );
        assert!(DeleteTemplate.prepare(create.clone()).is_err());
        assert!(ListTemplates
            .prepare(json!({"action":"registry.save"}))
            .is_err());
        create["entity"]["members"][0]["apiKey"] = json!("not allowed");
        assert!(SaveTemplate.prepare(create).is_err());
        assert!(ApplyTemplate
            .prepare(
                json!({"projectId":"p","templateId":"plan","templateRevision":1,"requestId":"r"})
            )
            .is_err());
    }

    #[test]
    fn classic_configuration_respects_role_models_and_template_scope() {
        let mut cmd = json!({"scopeSessionId":"a","projectId":"p","requestId":"r","enabled":true,
            "roleModels":{"planner":"p","workers":["a",null],"reviewer":"r"}});
        assert!(CollaborationSetting::SetClassic
            .prepare(cmd.clone())
            .is_ok());
        cmd["roleModels"]["workers"] = json!([4]);
        assert!(CollaborationSetting::SetClassic.prepare(cmd).is_err());
        let mut apply = json!({"scopeSessionId":"a","projectId":"p","requestId":"r","templateId":"t",
            "templateRevision":1,"rememberAsDefault":false});
        assert_eq!(
            CollaborationSetting::ApplyTemplate
                .prepare(apply.clone())
                .unwrap()["rememberAsDefault"],
            false
        );
        apply["rememberAsDefault"] = json!("false");
        assert!(CollaborationSetting::ApplyTemplate.prepare(apply).is_err());
    }

    #[test]
    fn team_settings_show_role_configuration_without_private_execution_data() {
        let fields = json!({"templateModel":"m","templateEffort":"high","roleDescription":"Review naming","subscriptions":["issues"]});
        let mut member = fields.clone();
        member["registrationDefaults"] = json!({"args":["private"]});
        member["toolResult"] = json!("private");
        let result = team_settings(
            json!({"projectId":"p","scopeSessionId":"s","allowCustomMembers":false,
            "failureReviewerCandidates":[],"members":[member]}),
        )
        .unwrap();
        assert_eq!(result["members"], json!([fields]));
    }

    #[test]
    fn team_settings_require_scope_and_explicit_reviewer_reset_and_exclude_messages() {
        let mut input = json!({"projectId":"p","scopeSessionId":"s","requestId":"r"});
        assert!(CollaborationSetting::SetReviewer
            .prepare(input.clone())
            .is_err());
        input["reviewerId"] = Value::Null;
        assert!(CollaborationSetting::SetReviewer.prepare(input).is_ok());
        let receipt=team_settings(json!({"projectId":"p","scopeSessionId":"s","allowCustomMembers":false,
          "failureReviewerCandidates":[],"events":[{"private":"message"}],"members":[{"name":"A","toolResult":"data"}]})).unwrap();
        assert!(receipt.get("events").is_none());
        assert_eq!(receipt["members"], json!([{"name":"A"}]));
    }
}
