//! Derive Debug measurements from the GUI-owned receipts. An observation collected
//! during an operation need not have been caused by that operation.
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

pub(super) fn query(
    path: &Path,
    input: &Value,
    mut collection_failures: Vec<Value>,
) -> Result<Value, String> {
    // Keep the existing precedence of read/decode failures over invalid filters.
    let filter = Filter::parse(input);
    let mut dropped = 0;
    let mut matched = Vec::new();
    if path.try_exists().map_err(|error| error.to_string())? {
        for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let mut record: Value =
                serde_json::from_slice(&fs::read(&path).map_err(|error| error.to_string())?)
                    .map_err(|error| error.to_string())?;
            if !record.is_object() {
                return Err(format!("debug_invalid_metric_receipt: {}", path.display()));
            }
            let Ok(filter) = &filter else { continue };
            if input
                .get("operationId")
                .is_some_and(|id| record["operationId"] != *id)
            {
                continue;
            }
            record["recordRef"] = json!(path);
            if record["coverage"] == "unavailable" {
                collection_failures.push(record);
                continue;
            }
            dropped += record["components"]["dropped"].as_u64().unwrap_or(0);
            let samples = filter.samples(&record);
            if !samples.is_empty() {
                matched.push((record, samples));
            }
        }
    }
    let filter = filter?;
    // Stable ties preserve enumeration order. Sort by collection time even when
    // the selected span occurred before the operation that collected it.
    matched.sort_by_key(|(record, _)| record["acceptedAtMs"].as_u64());
    collection_failures.sort_by_key(|record| record["acceptedAtMs"].as_u64());
    let mut records = Vec::with_capacity(matched.len());
    let mut samples = Vec::new();
    for (record, mut spans) in matched {
        records.push(record);
        samples.append(&mut spans);
    }
    // json! serializes its arguments by reference. Move the large arrays instead.
    let mut result = json!({
        "filters": input,
        "coverage": {
            "scope": "selected samples; records retain complete source receipts",
            "droppedComponentMeasurements": dropped,
            "inFlight": "not-collected",
            "durationMeaning": "measured stages; sums are not task wall time"
        }
    });
    result["coverage"]["collectionFailures"] = Value::Array(collection_failures);
    result["summaries"] = Value::Array(summarize(&samples, &filter.groups));
    result["samples"] = Value::Array(samples);
    result["records"] = Value::Array(records);
    Ok(result)
}

struct Filter<'a> {
    input: &'a Value,
    from: Option<f64>,
    to: Option<f64>,
    groups: Vec<&'a str>,
}

impl<'a> Filter<'a> {
    fn parse(input: &'a Value) -> Result<Self, String> {
        let bound = |field: &str| -> Result<Option<f64>, String> {
            match input.get(field) {
                None => Ok(None),
                Some(value) => value
                    .as_f64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .filter(|number| number.is_finite() && *number >= 0.0)
                    .map(Some)
                    .ok_or_else(|| format!("debug_invalid_metric_{field}")),
            }
        };
        let from = bound("fromMs")?;
        let to = bound("toMs")?;
        if from.zip(to).is_some_and(|(from, to)| from > to) {
            return Err("debug_invalid_metric_time_range".into());
        }
        let groups: Vec<&str> = match input.get("groupBy") {
            None => "event,status",
            Some(value) => value.as_str().ok_or("debug_invalid_metric_group_by")?,
        }
        .split(',')
        .filter(|field| !field.is_empty())
        .collect();
        if groups
            .iter()
            .any(|field| !matches!(*field, "component" | "event" | "status" | "surface"))
        {
            return Err("debug_invalid_metric_group_by".into());
        }

        Ok(Self {
            input,
            from,
            to,
            groups,
        })
    }

    fn samples(&self, record: &Value) -> Vec<Value> {
        let input = self.input;
        let mut samples = Vec::new();
        let matches = |sample: &Value| {
            [
                ("operationId", "operationId"),
                ("component", "componentId"),
                ("event", "event"),
                ("status", "status"),
                ("surface", "surface"),
                ("phase", "phase"),
            ]
            .iter()
            .all(|(filter, field)| {
                input
                    .get(*filter)
                    .is_none_or(|value| *value == sample[*field])
            }) && self.from.is_none_or(|bound| {
                sample["occurredAtMs"]
                    .as_f64()
                    .is_some_and(|time| time >= bound)
            }) && self.to.is_none_or(|bound| {
                sample["occurredAtMs"]
                    .as_f64()
                    .is_some_and(|time| time <= bound)
            })
        };
        if input["kind"] != "component" && record["kind"] == "ui" {
            for (phase, duration, clock, pointer) in [
                (
                    "response-observed",
                    &record["responseDurationMs"],
                    "gui.monotonic",
                    "/responseDurationMs",
                ),
                (
                    "observation-total",
                    &record["totalDurationMs"],
                    "gui.monotonic",
                    "/totalDurationMs",
                ),
                (
                    "screenshot",
                    &record["screenshot"]["durationMs"],
                    "gui.monotonic",
                    "/screenshot/durationMs",
                ),
                (
                    "dom-handler",
                    &record["result"]["timing"]["handlerDurationMs"],
                    "webview.performance",
                    "/result/timing/handlerDurationMs",
                ),
                (
                    "dom-observed",
                    &record["result"]["timing"]["observedDurationMs"],
                    "webview.performance",
                    "/result/timing/observedDurationMs",
                ),
            ] {
                // Native actions do not contain DOM stages; they are inapplicable.
                if phase.starts_with("dom-") && record["result"]["timing"].is_null() {
                    continue;
                }
                if phase == "screenshot" && record["screenshot"]["status"] == "not-requested" {
                    continue;
                }
                let sample = json!({"owner":"gui","operationId":record["operationId"],"recordRef":record["recordRef"],"sourcePointer":pointer,"surface":record["target"],"event":record["name"],"phase":phase,"status":record["status"],"occurredAtMs":record["acceptedAtMs"],"clockDomain":clock,"durationMs":duration,"association":"operation"});
                if matches(&sample) {
                    samples.push(sample);
                }
            }
        }
        for (index, span) in record["components"]["records"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let observation = span.get("observation");
            if input["kind"] == "ui" && observation.is_none() {
                continue;
            }
            let phase = if observation.is_some() {
                "interaction-observation"
            } else if matches!(
                span["event"].as_str(),
                Some("plugin.mount" | "plugin.update")
            ) {
                "plugin-renderer"
            } else {
                "component-handler"
            };
            let mut sample = json!({"owner":"gui","operationId":record["operationId"],"recordRef":record["recordRef"],"sourcePointer":format!("/components/records/{index}"),"surface":record["target"],"componentId":span["componentId"],"event":span["event"],"phase":phase,"status":span["outcome"],"occurredAtMs":span["occurredAtMs"],"clockDomain":span["clockDomain"],"durationMs":span["durationMs"],"association":"collection-receipt"});
            if let Some(fields) = observation {
                sample["observation"] = fields.clone();
                sample["webviewTimeMs"] = span["startedAt"].clone();
            }
            if matches(&sample) {
                samples.push(sample);
            }
        }

        samples
    }
}

fn summarize(samples: &[Value], groups: &[&str]) -> Vec<Value> {
    let mut grouped: BTreeMap<String, (Value, Vec<&Value>)> = BTreeMap::new();
    for sample in samples {
        // Always split phase and clock domain, even if callers omit them.
        let mut key = json!({"phase":sample["phase"],"clockDomain":sample["clockDomain"]});
        for group in groups {
            key[*group] = sample[if *group == "component" {
                "componentId"
            } else {
                *group
            }]
            .clone();
        }
        grouped
            .entry(key.to_string())
            .or_insert_with(|| (key, Vec::new()))
            .1
            .push(sample);
    }
    grouped
        .into_values()
        .map(|(group, rows)| {
            let mut values: Vec<f64> = rows
                .iter()
                .filter_map(|row| row["durationMs"].as_f64())
                .filter(|duration| duration.is_finite() && *duration >= 0.0)
                .collect();
            values.sort_by(f64::total_cmp);
            let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
            for row in &rows {
                let status = row["status"].as_str().unwrap_or("unrecorded");
                *statuses.entry(status.into()).or_default() += 1;
            }
            let total = (!values.is_empty()).then(|| values.iter().sum::<f64>());
            let percentile = |fraction: f64| {
                let rank = (values.len() as f64 * fraction).ceil() as usize;
                values.get(rank.saturating_sub(1)).copied()
            };
            let refs: Vec<_> = rows
                .iter()
                .map(|row| {
                    json!({
                        "recordRef": row["recordRef"],
                        "sourcePointer": row["sourcePointer"]
                    })
                })
                .collect();
            let mut summary = json!({
                "group": group,
                "requestSamples": rows.len(),
                "validDurationSamples": values.len(),
                "missingDurationSamples": rows.len() - values.len(),
                "statuses": statuses,
                "totalDurationMs": total,
                "minDurationMs": values.first(),
                "maxDurationMs": values.last(),
                "meanDurationMs": total.map(|sum|sum/values.len() as f64),
                "p50DurationMs": percentile(0.5),
                "p95DurationMs": percentile(0.95),
                "percentileMethod": "nearest-rank"
            });
            summary["sampleRefs"] = Value::Array(refs);
            summary
        })
        .collect()
}
