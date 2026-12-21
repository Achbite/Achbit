use super::*;

struct Store(std::path::PathBuf);
impl Store {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(random_id("achbit-store-test").unwrap().replace(':', "-"));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn path(&self) -> std::path::PathBuf {
        self.0.join("session.sqlite3")
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn runtime_snapshot() -> Value {
    json!({
        "agentCapabilities": {"messaging":true,"continuation":true,"delegation":true},
        "permissions": crate::settings_api::permission_settings(&json!({})),
        "contextManagement": {"enabled": false, "thresholdTokens": 500_000},
        "runRuntimeSnapshotRef": "run-runtime:test",
        "extensionGenerationRef": "extension-generation:test",
        "kernelCatalogSnapshotRef": "kernel-catalog:test",
        "provider": {
            "providerRuntimeRef": "provider-runtime:test",
            "profileId": "profile:test",
            "contextWindowTokens": 1000,
            "maxOutputTokens": 100,
            "apiSurface": "chatCompletions",
            "hostedWebSearch": "none"
        },
        "webSearch": {"owner":"unavailable"},
        "environment": {
            "os":"fixture", "arch":"fixture", "locale":null, "responseLanguage":null,
            "userShell":null, "executionTarget":{"kind":"native"},
            "shell":{"tool":"bash", "executable":"bash", "dialect":"bash"},
            "executionPath":"fixture-bin", "shellAvailable":true,
            "workspaceShellSupported":true, "developerCommands":[]
        },
        "instructions": [],
        "tools": [],
        "toolPromptContributions": [],
        "providerToolAliases": [
            {"canonicalName":"interaction.request","wireName":"interaction_request"},
            {"canonicalName":"plan.publish","wireName":"plan_publish"}
        ],
        "selectedPlugins": {
            "catalogRevision": "plugin-catalog:test",
            "plugins": []
        }
    })
}

fn append_model_settings_and_rejected_call(journal: &LocalAgentJournal) {
    let settings = json!({"profileId":"profile:test","reasoningEffortOverride":"high"});
    let result = journal
        .commit_command(&json!({
            "command": {
                "schemaVersion": COMMAND_VERSION,
                "type":"session.model-settings.set", "sessionId":"session:loop",
                "commandId":"command:settings", "settings":settings
            },
            "events":[{
                "type":"session.model-settings.updated", "sessionId":"session:loop",
                "payload":{"commandId":"command:settings","settings":settings}
            }],
            "reply":{
                "schemaVersion":REPLY_VERSION,"sessionId":"session:loop",
                "commandId":"command:settings","status":"accepted","revision":0
            }
        }))
        .expect("save settings through the real SQLite command transaction");
    assert_eq!(result["status"], "accepted");
    journal.append(&json!({
        "type":"run.started", "sessionId":"session:loop", "runId":"run:loop",
        "payload":{"inputMessageId":"message:loop","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}
    })).unwrap();
    journal.append(&json!({
        "type":"context.composed", "sessionId":"session:loop", "runId":"run:loop",
        "payload":{
            "providerRequestId":"provider-request:loop","purpose":"agent","responseConstraint":"normal",
            "dynamicInstructionBytes":0,"messages":[],"workspaceBindings":[],"tools":[],
            "partitions":[
                {"kind":"instructions","itemCount":0,"requestShapeUnits":1},
                {"kind":"sessionControls","itemCount":0,"requestShapeUnits":0},
                {"kind":"tools","itemCount":0,"requestShapeUnits":0},
                {"kind":"workspaceBindings","itemCount":0,"requestShapeUnits":0},
                {"kind":"contextProviders","itemCount":0,"requestShapeUnits":0},
                {"kind":"journalMessages","itemCount":0,"requestShapeUnits":0},
                {"kind":"filesystemReferences","itemCount":0,"requestShapeUnits":0}
            ]
        }
    })).unwrap();
    journal.append(&json!({
        "type":"tool.requested", "sessionId":"session:loop", "runId":"run:loop","callId":"call:loop",
        "payload":{
            "providerCallId":"provider-call:loop","attemptId":"attempt:loop","toolName":"bash",
            "input":{"command":"pwd","executionMode":"read"}
        }
    })).unwrap();
    journal
        .append(&json!({
            "type":"provider.turn.settled", "sessionId":"session:loop", "runId":"run:loop",
            "payload":{
                "outcome":"completed","providerRequestId":"provider-request:loop","purpose":"agent",
                "providerRuntimeRef":"provider-runtime:test","orderedCallIds":["call:loop"]
            }
        }))
        .unwrap();
    let event = journal.append(&json!({
        "type":"tool.input-rejected", "sessionId":"session:loop", "runId":"run:loop","callId":"call:loop",
        "payload":{"rejection":{
            "sessionId":"session:loop","runId":"run:loop","callId":"call:loop","attemptId":"attempt:loop",
            "extensionGenerationRef":"extension-generation:test","kernelCatalogSnapshotRef":"kernel-catalog:test",
            "toolBindingRef":"tool-binding:bash","toolName":"bash","rejectedAt":"2026-09-07T00:00:00Z",
            "input":{"command":"pwd","executionMode":"read"},
            "error":{"code":"tool_input_invalid","message":"Tool was not executed.","issues":[{
                "path":"$.executionMode","rule":"additionalProperties","message":"Remove this undeclared field."
            }]}
        }}
    })).expect("persist the rejected input without an execution record");
    assert_eq!(event["type"], "tool.input-rejected");
}

fn settings_commit(command_id: &str) -> Value {
    let settings = json!({"profileId":"profile:test","reasoningEffortOverride":"high"});
    json!({
        "command":{"schemaVersion":COMMAND_VERSION,"type":"session.model-settings.set",
            "sessionId":"session:loop","commandId":command_id,"settings":settings},
        "events":[{"type":"session.model-settings.updated","sessionId":"session:loop",
            "payload":{"commandId":command_id,"settings":settings}}],
        "reply":{"schemaVersion":REPLY_VERSION,"sessionId":"session:loop","commandId":command_id,
            "status":"accepted","revision":0}
    })
}

mod context_storage;
mod history;
mod permissions;
mod provider;
mod recovery;
mod session;
