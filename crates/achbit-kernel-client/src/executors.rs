//! Local operator access to the registered executor catalog.
use super::*;
use serde::Serialize;
use serde_json::Map;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorEdit {
    expected_revision: u64,
    entity: Map<String, Value>,
}

impl ExecutorEdit {
    fn id(&self) -> KernelClientResult<&str> {
        let invalid = |reason: &str| KernelClientError::Api(reason.into());
        let id = self
            .entity
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && *id == id.trim())
            .ok_or_else(|| invalid("Executor registration requires an ID"))?;
        if id == "native" || self.entity.get("kind").and_then(Value::as_str) == Some("native") {
            return Err(invalid("The bundled Achbit executor is reserved"));
        }
        if self.expected_revision > i64::MAX as u64 {
            return Err(invalid("Invalid expectedRevision"));
        }
        for (field, value) in &self.entity {
            let valid = match field.as_str() {
                "id" | "name" | "kind" | "executable" | "model" | "effort" | "transport"
                | "launchMode" | "accountProfile" => value.is_string(),
                "enabled" | "networkAccess" => value.is_boolean(),
                "timeoutMs" => value.is_u64(),
                "officialSubagents" => {
                    value.is_null() || matches!(value.as_str(), Some("allowed" | "disabled"))
                }
                "args" => value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string)),
                _ => false,
            };
            if !valid {
                return Err(invalid("Unknown or invalid executor registration field"));
            }
        }
        if self.expected_revision == 0 {
            if !["kind", "name", "executable"].iter().all(|key| {
                self.entity
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            }) {
                return Err(invalid("New executor requires kind, name and executable"));
            }
        } else if self.entity.len() == 1 {
            return Err(invalid("An executor update requires at least one change"));
        }
        Ok(id)
    }

    fn save_request(self, mut entity: Map<String, Value>) -> Value {
        if self.expected_revision == 0 {
            entity.insert("enabled".into(), json!(false));
            if self.entity.get("kind").and_then(Value::as_str) == Some("codex") {
                entity.insert("accountProfile".into(), json!("official"));
            }
        }
        entity.extend(self.entity);
        json!({"action":"registry.save","expectedRevision":self.expected_revision,"entity":entity})
    }
}

// Project only operator-confirmable settings. Argument lists, raw third-party
// handshake payloads and account material do not belong in a chat or CLI receipt.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorSummary {
    id: String,
    name: String,
    kind: String,
    enabled: bool,
    executable: String,
    revision: u64,
    model: String,
    effort: String,
    network_access: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    official_subagents: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    probe: Option<ExecutorProbeReceipt>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExecutorProbeReceipt {
    status: String,
    revision: u64,
    verified_at: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExecutorInventory {
    registrations: Vec<ExecutorSummary>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExecutorVerification {
    kind: String,
    executable: String,
    protocol: String,
    available: bool,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

impl ExecutorVerification {
    fn from_host(value: Value) -> KernelClientResult<Self> {
        let installation_only =
            value["kind"] == "custom" && value["details"]["verified"] == "installation-only";
        let mut receipt: Self = serde_json::from_value(value)?;
        if installation_only {
            receipt.scope = Some("installation-only".into());
        }
        Ok(receipt)
    }
}

impl HttpKernelClient {
    pub async fn executors(&self) -> KernelClientResult<ExecutorInventory> {
        self.collaboration_request(&json!({"action":"registry.list"}))
            .await
    }

    pub async fn register_executor(
        &self,
        edit: ExecutorEdit,
    ) -> KernelClientResult<ExecutorSummary> {
        let id = edit.id()?;
        let previous = if edit.expected_revision == 0 {
            Map::new()
        } else {
            // The Host owns compare-and-save. Reuse the persisted argument list
            // and other omitted fields privately, even when the CLI omits them in output.
            let mut previous: Map<String, Value> = self
                .collaboration_request(&json!({"action":"registry.resolve","id":id}))
                .await?;
            if previous.get("kind").and_then(Value::as_str) == Some("native") {
                return Err(KernelClientError::Api(
                    "The bundled Achbit executor is reserved".into(),
                ));
            }
            for generated in ["revision", "accountHome", "probe"] {
                previous.remove(generated);
            }
            previous
        };
        self.collaboration_request(&edit.save_request(previous))
            .await
    }

    pub async fn verify_executor(&self, id: &str) -> KernelClientResult<ExecutorVerification> {
        if id.is_empty() || id != id.trim() || id == "native" {
            return Err(KernelClientError::Api(
                "The bundled Achbit executor is reserved".into(),
            ));
        }
        ExecutorVerification::from_host(
            self.collaboration_request(&json!({"action":"registry.probe","id":id}))
                .await?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executor_edits_fix_the_action_and_preserve_private_fields_on_partial_updates() {
        let old = json!({"id":"local","name":"Local","kind":"custom","executable":"/opt/local",
            "args":["private-argument"],"transport":"oneshot-stdio","enabled":false,"timeoutMs":4200});
        let edit: ExecutorEdit = serde_json::from_value(json!({"expectedRevision":3,
            "entity":{"id":"local","enabled":true}}))
        .unwrap();
        assert_eq!(edit.id().unwrap(), "local");
        let mut expected = old.clone();
        expected["enabled"] = json!(true);
        assert_eq!(
            edit.save_request(old.as_object().unwrap().clone()),
            json!({"action":"registry.save","expectedRevision":3,"entity":expected})
        );
        let new = json!({"expectedRevision":0,"entity":{"id":"c","name":"Codex","kind":"codex","executable":"codex"}});
        let default: ExecutorEdit = serde_json::from_value(new.clone()).unwrap();
        let defaults = default.save_request(Map::new());
        assert_eq!(defaults["entity"]["enabled"], false);
        assert_eq!(defaults["entity"]["accountProfile"], "official");
        let mut opted_in = new;
        opted_in["entity"]["enabled"] = json!(true);
        opted_in["entity"]["accountProfile"] = json!("managed");
        opted_in["entity"]["officialSubagents"] = json!("disabled");
        let explicit = serde_json::from_value::<ExecutorEdit>(opted_in)
            .unwrap()
            .save_request(Map::new());
        assert_eq!(explicit["entity"]["enabled"], true);
        assert_eq!(explicit["entity"]["accountProfile"], "managed");
        assert_eq!(explicit["entity"]["officialSubagents"], "disabled");
        for policy in [json!("allowed"), json!("disabled"), Value::Null] {
            let update: ExecutorEdit = serde_json::from_value(
                json!({"expectedRevision":1,"entity":{"id":"c","officialSubagents":policy}}),
            )
            .unwrap();
            assert!(update.id().is_ok());
            assert_eq!(
                update.save_request(explicit["entity"].as_object().unwrap().clone())["entity"]
                    ["officialSubagents"],
                policy
            );
        }
        for invalid in [
            json!({"entity":{"id":"x","enabled":true}}),
            json!({"expectedRevision":-1,"entity":{"id":"x"}}),
            json!({"expectedRevision":0,"projectId":"p","entity":{"id":"x"}}),
            json!({"expectedRevision":0,"action":"registry.account.login","entity":{"id":"x"}}),
            json!({"expectedRevision":0,"entity":{"id":"x","kind":"codex","name":"Codex"}}),
            json!({"expectedRevision":3,"entity":{"id":"native","enabled":false}}),
            json!({"expectedRevision":3,"entity":{"id":" native ","enabled":false}}),
            json!({"expectedRevision":3,"entity":{"id":"x","kind":"native"}}),
            json!({"expectedRevision":3,"entity":{"id":"x","networkAccess":"true"}}),
            json!({"expectedRevision":3,"entity":{"id":"x","authToken":"private"}}),
            json!({"expectedRevision":3,"entity":{"id":"x","officialSubagents":true}}),
            json!({"expectedRevision":3,"entity":{"id":"x","action":"registry.account.logout"}}),
        ] {
            assert!(!serde_json::from_value::<ExecutorEdit>(invalid)
                .is_ok_and(|edit| edit.id().is_ok()));
        }
    }

    #[test]
    fn executor_output_contains_registration_and_probe_metadata_only() {
        let input = json!({"registrations":[{"id":"x","kind":"custom","name":"X","enabled":true,
            "executable":"/opt/x","revision":1,"model":"","effort":"","networkAccess":false,
            "accountHome":"private","args":["private"],"account":{"token":"private"},
            "probe":{"status":"verified","revision":1,"verifiedAt":"timestamp","details":{"private":"payload"}}}],
            "templates":[{"private":"template"}]});
        let output = json!(serde_json::from_value::<ExecutorInventory>(input).unwrap());
        assert_eq!(
            output["registrations"][0]["probe"],
            json!({"status":"verified","revision":1,"verifiedAt":"timestamp"})
        );
        assert!(!output.to_string().contains("private"));
        assert!(output.get("templates").is_none());
        let result: ExecutorVerification =
            serde_json::from_value(json!({"kind":"pi","executable":"pi",
            "protocol":"pi-rpc","available":true,"details":{"private":"raw-hello"}}))
            .unwrap();
        assert_eq!(
            json!(result),
            json!({"kind":"pi","executable":"pi","protocol":"pi-rpc","available":true})
        );
        let result = ExecutorVerification::from_host(
            json!({"kind":"custom","executable":"/opt/c","protocol":"oneshot-stdio",
            "available":true,"details":{"verified":"installation-only","private":"opaque"}}),
        )
        .unwrap();
        assert_eq!(json!(result)["scope"], "installation-only");
    }
}
