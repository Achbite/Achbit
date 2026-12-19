#[path = "../../../shells/shared/native_browser/debug_metrics.rs"]
mod debug_metrics;

use serde_json::{json, Value};
use std::{fs, path::Path};

fn receipt(dir: &Path, id: &str, accepted: u64, event: &str) -> Value {
    let record = json!({
        "kind":"ui", "operationId":id, "target":"main", "name":"click",
        "status":"partial","acceptedAtMs":accepted,"responseDurationMs":0,
        "screenshot":{"status":"not-requested"},
        "result":{"before":{"text":"old"},"after":{"text":"new"},"extension":[1,2,3]},
        "components":{"dropped":2,"records":[
            {"componentId":"panel","event":"plugin.mount","occurredAtMs":12,"outcome":"ready"},
            {"componentId":"reading","event":event,"occurredAtMs":42,"durationMs":1,"outcome":"ok","clockDomain":"web","observation":{"visible":true}},
            {"componentId":"reading","event":event,"occurredAtMs":42,"durationMs":5,"outcome":"ok","clockDomain":"web","observation":{}}
        ]}
    });
    fs::write(dir.join(format!("{id}.json")), record.to_string()).unwrap();
    record
}

#[test]
fn event_filter_keeps_whole_sources_sample_pointers_order_and_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    receipt(path, "later", 102, "viewport");
    let mut first = receipt(path, "earlier", 101, "viewport");
    receipt(path, "other", 99, "update");
    let failure = json!({"coverage":"unavailable","error":"view failed"});
    let filter = json!({"kind":"component","component":"reading","surface":"main","status":"ok",
        "event":"viewport","phase":"interaction-observation","fromMs":"42","toMs":42,"groupBy":"component,event,surface"});
    let result = debug_metrics::query(path, &filter, vec![failure.clone()]).unwrap();
    first["recordRef"] = json!(path.join("earlier.json"));
    assert_eq!(result["records"][0], first);
    assert_eq!(result["records"][1]["operationId"], "later");
    assert_eq!(result["records"].as_array().unwrap().len(), 2);
    assert_eq!(result["filters"], filter);
    assert_eq!(result["coverage"]["droppedComponentMeasurements"], 6);
    assert_eq!(result["coverage"]["collectionFailures"], json!([failure]));
    let summary = &result["summaries"][0];
    assert_eq!(summary["requestSamples"], 4);
    assert_eq!(summary["p50DurationMs"], 1.0);
    assert_eq!(summary["p95DurationMs"], 5.0);
    for (i, sample) in result["samples"].as_array().unwrap().iter().enumerate() {
        let record = &result["records"][i / 2];
        assert_eq!(sample["recordRef"], record["recordRef"]);
        assert_eq!(
            sample["sourcePointer"],
            format!("/components/records/{}", 1 + i % 2)
        );
        let span = record
            .pointer(sample["sourcePointer"].as_str().unwrap())
            .unwrap();
        assert_eq!(sample["observation"], span["observation"]);
        assert_eq!(
            summary["sampleRefs"][i],
            json!({"recordRef":record["recordRef"],"sourcePointer":sample["sourcePointer"]})
        );
    }
}

#[test]
fn zero_matches_do_not_hide_losses_or_file_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    receipt(path, "op", 1, "viewport");
    receipt(path, "outside", 2, "viewport");
    fs::write(path.join("ignored.pending"), b"{").unwrap();
    let failure = json!({"coverage":"unavailable","error":"collection failed"});
    let filter = json!({"kind":"event","operationId":"op","event":"absent"});
    let result = debug_metrics::query(path, &filter, vec![failure.clone()]).unwrap();
    for key in ["records", "samples", "summaries"] {
        assert_eq!(result[key], json!([]));
    }
    assert_eq!(result["coverage"]["collectionFailures"][0], failure);
    assert_eq!(result["coverage"]["droppedComponentMeasurements"], 2);
    let invalid = json!({"fromMs":3,"toMs":2});
    assert_eq!(
        debug_metrics::query(path, &invalid, vec![]).unwrap_err(),
        "debug_invalid_metric_time_range"
    );
    assert_eq!(
        debug_metrics::query(path, &json!({"groupBy":"duration"}), vec![]).unwrap_err(),
        "debug_invalid_metric_group_by"
    );
    fs::write(path.join("broken.json"), b"{").unwrap();
    let error = serde_json::from_slice::<Value>(b"{")
        .unwrap_err()
        .to_string();
    for params in [&filter, &invalid] {
        assert_eq!(
            debug_metrics::query(path, params, vec![]).unwrap_err(),
            error
        );
    }
}

#[test]
fn native_and_observation_phases_preserve_missing_and_zero_durations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    receipt(path, "op", 1, "viewport");
    let result = debug_metrics::query(path, &json!({"kind":"ui"}), vec![]).unwrap();
    let samples = result["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 4);
    assert_eq!(samples[0]["durationMs"], 0);
    assert!(samples[1]["durationMs"].is_null());
    assert_eq!(samples[2]["phase"], "interaction-observation");
    let all = debug_metrics::query(path, &json!({"kind":"event"}), vec![]).unwrap();
    assert_eq!(all["samples"].as_array().unwrap().len(), 5);
    assert_eq!(all["samples"][2]["phase"], "plugin-renderer");
}

#[test]
fn missing_history_is_empty_but_directory_errors_are_visible() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("debug");
    let path = parent.join("ui");
    let empty = debug_metrics::query(&path, &json!({}), vec![]).unwrap();
    assert_eq!(empty["records"], json!([]));
    fs::write(&parent, "not a directory").unwrap();
    assert_eq!(
        debug_metrics::query(&path, &json!({}), vec![]).unwrap_err(),
        fs::read_dir(path).unwrap_err().to_string()
    );
}

#[test]
fn invalid_grouping_is_not_a_request_for_default_groups() {
    let dir = tempfile::tempdir().unwrap();
    for grouping in [json!(null), json!(42), json!({"by":"component"})] {
        assert_eq!(
            debug_metrics::query(dir.path(), &json!({"groupBy": grouping}), vec![]).unwrap_err(),
            "debug_invalid_metric_group_by"
        );
    }
}

#[test]
fn null_receipt_is_not_empty_history_even_with_an_operation_filter() {
    let dir = tempfile::tempdir().unwrap();
    let receipt = dir.path().join("bad.json");
    fs::write(&receipt, "null").unwrap();
    assert_eq!(
        debug_metrics::query(dir.path(), &json!({"operationId":"one"}), vec![]).unwrap_err(),
        format!("debug_invalid_metric_receipt: {}", receipt.display())
    );
}
