//! Local, read-only preview shared by terminal clients. No Agent command is submitted.
use crate::i18n::Language;
use achbit_kernel_client::HttpKernelClient;
use serde_json::Value;

pub async fn read(
    client: &HttpKernelClient,
    filter: &str,
    language: Language,
) -> Result<Value, String> {
    if !matches!(filter, "" | "all" | "old" | "pending" | "archived") {
        return Err(language.text("terminal.storageUsage").into());
    }
    let mut overview = client.storage_overview().await.map_err(|e| e.to_string())?;
    if !filter.is_empty() {
        overview["preview"] = client
            .storage_sessions(filter)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(overview)
}

pub async fn display(
    client: &HttpKernelClient,
    input: &str,
    language: Language,
) -> Result<String, String> {
    let data = read(
        client,
        input.trim_start_matches("/storage").trim(),
        language,
    )
    .await?;
    let get = |name: &str| {
        data[name]
            .as_u64()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".into())
    };
    let size = |v: &Value| {
        v.as_u64()
            .map(|n| format!("{:.1} MiB", n as f64 / 1048576.0))
            .unwrap_or_else(|| "—".into())
    };
    let mut output = language.format(
        "terminal.storageSummary",
        &[
            get("main"),
            get("branches"),
            get("agents"),
            get("messages"),
            get("runs"),
            size(&data["storage"]["totalBytes"]),
            size(&data["storage"]["sharedBytes"]),
            size(&data["storage"]["reclaimableBytes"]),
            get("archived"),
            get("pending"),
        ],
    );
    if data["indexing"].as_u64().unwrap_or_default() > 0 {
        output.push_str(&format!("\n{}", language.text("terminal.storageIndexing")));
    }
    if let Some(rows) = data["preview"]["items"].as_array() {
        output.push_str(&format!("\n\n{}", language.text("terminal.storagePreview")));
        for row in rows {
            let title: String = row["title"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            output.push_str(&format!(
                "\n{} · {} · {} / {} · {}",
                row["id"].as_str().unwrap_or_default(),
                size(&row["privateBytes"]),
                row["agents"],
                row["branches"],
                title
            ));
        }
    }
    output.push_str(&format!("\n\n{}", language.text("terminal.storageUsage")));
    Ok(output)
}
