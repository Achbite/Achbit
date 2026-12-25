use achbit_kernel_abi::{valid_logical_path, valid_media_type, MAX_MESSAGE_FILESYSTEM_REFERENCES};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemReference {
    pub reference_id: String,
    pub workspace_id: String,
    pub logical_path: String,
    pub display_name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl<'de> Deserialize<'de> for FilesystemReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum WireReference {
            File {
                reference_id: String,
                workspace_id: String,
                logical_path: String,
                display_name: String,
                media_type: String,
                byte_length: u64,
                source: Option<String>,
            },
            Directory {
                reference_id: String,
                workspace_id: String,
                logical_path: String,
                display_name: String,
            },
        }

        Ok(match WireReference::deserialize(deserializer)? {
            WireReference::File {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                media_type,
                byte_length,
                source,
            } => Self {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                kind: "file".to_string(),
                media_type: Some(media_type),
                byte_length: Some(byte_length),
                source,
            },
            WireReference::Directory {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
            } => Self {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                kind: "directory".to_string(),
                media_type: None,
                byte_length: None,
                source: None,
            },
        })
    }
}

pub(super) fn is_normalized_logical_path(value: &str) -> bool {
    value == "."
        || (!value.is_empty()
            && !value.starts_with('/')
            && !value.ends_with('/')
            && value
                .split('/')
                .all(|segment| !segment.is_empty() && segment != "." && segment != ".."))
}

pub(crate) fn invalid_filesystem_references(references: &[FilesystemReference]) -> bool {
    if references.len() > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return true;
    }
    let mut reference_ids = HashSet::new();
    let mut targets = HashSet::new();
    references.iter().any(|reference| {
        reference.reference_id.is_empty()
            || reference.workspace_id.is_empty()
            || reference.display_name.is_empty()
            || !valid_logical_path(&reference.logical_path)
            || !reference_ids.insert(reference.reference_id.as_str())
            || !targets.insert((
                reference.workspace_id.as_str(),
                reference.logical_path.as_str(),
            ))
            || match reference.kind.as_str() {
                "directory" => {
                    reference.logical_path != "."
                        || reference.media_type.is_some()
                        || reference.byte_length.is_some()
                        || reference.source.is_some()
                }
                "file" => {
                    reference.logical_path == "."
                        || reference
                            .media_type
                            .as_deref()
                            .is_none_or(|media_type| !valid_media_type(media_type))
                        || reference.byte_length.is_none()
                        || reference
                            .source
                            .as_deref()
                            .is_some_and(|source| source != "pastedText")
                }
                _ => true,
            }
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactProjection {
    pub session_id: String,
    pub run_id: String,
    pub call_id: String,
    pub record_id: String,
    pub content_type: String,
    pub content_mode: String,
    pub created_at: String,
    pub modified_at: Option<String>,
    pub resource_key: Option<String>,
    pub source_page: Option<serde_json::Value>,
    pub artifact_id: String,
    pub label: String,
    pub workspace_id: Option<String>,
    pub logical_path: Option<String>,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverableProjection {
    #[serde(flatten)]
    pub artifact: ArtifactProjection,
    pub delivery_id: String,
    pub presentation_run_id: String,
    pub presented_at: String,
    pub updated_at: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationResourceReadRequest<'a> {
    pub workspace_id: &'a str,
    pub logical_path: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachConversationDirectoryIndexRequest<'a> {
    pub path: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemReferencePathInput {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveConversationFilesystemReferencesRequest {
    pub references: Vec<FilesystemReferencePathInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationResourceReadResult {
    pub workspace_id: String,
    pub logical_path: String,
    pub content: String,
    pub size_bytes: u64,
    pub start_line: u64,
    pub end_line: u64,
    pub next_byte: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeProjection {
    pub workspace_id: String,
    pub path: String,
    pub kind: String,
    pub before: FileChangeSide,
    pub after: FileChangeSide,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeSide {
    pub exists: bool,
    pub content_ref: Option<String>,
    pub size_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeRound {
    pub run_id: String,
    pub record_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeContent {
    pub workspace_id: String,
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}
impl FileChangeContent {
    pub fn unified_diff(&self) -> String {
        let before: Vec<_> = self
            .before
            .as_deref()
            .unwrap_or("")
            .split_inclusive('\n')
            .collect();
        let after: Vec<_> = self
            .after
            .as_deref()
            .unwrap_or("")
            .split_inclusive('\n')
            .collect();
        let prefix = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let start = prefix.saturating_sub(3);
        let old_end = (before.len() - suffix + 3).min(before.len());
        let new_end = (after.len() - suffix + 3).min(after.len());
        let mut output = format!(
            "--- {}\n+++ {}\n@@ -{},{} +{},{} @@\n",
            if self.before.is_some() {
                self.path.as_str()
            } else {
                "/dev/null"
            },
            if self.after.is_some() {
                self.path.as_str()
            } else {
                "/dev/null"
            },
            if old_end == start { 0 } else { start + 1 },
            old_end - start,
            if new_end == start { 0 } else { start + 1 },
            new_end - start
        );
        let mut line = |marker: char, text: &str| {
            output.push(marker);
            output.push_str(text);
            if !text.ends_with('\n') {
                output.push_str("\n\\ No newline at end of file\n");
            }
        };
        for value in &before[start..prefix] {
            line(' ', value);
        }
        for value in &before[prefix..before.len() - suffix] {
            line('-', value);
        }
        for value in &after[prefix..after.len() - suffix] {
            line('+', value);
        }
        for value in &before[before.len() - suffix..old_end] {
            line(' ', value);
        }
        output
    }
}
