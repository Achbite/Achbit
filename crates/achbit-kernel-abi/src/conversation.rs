//! Shared value formats used by the Session journal and its Rust clients.

pub const MAX_MESSAGE_FILESYSTEM_REFERENCES: usize = 8;

/// Check the final attachment count before the client uploads text or the Host saves it.
pub fn message_text_attachment<'a>(
    command: &'a serde_json::Value,
    field: &str,
) -> Result<Option<&'a str>, (&'static str, &'static str)> {
    let count = match command.get("filesystemReferences") {
        None => 0,
        Some(serde_json::Value::Array(items)) => items.len(),
        Some(_) => {
            return Err((
                "filesystem_reference_invalid",
                "filesystemReferences must be an array.",
            ))
        }
    };
    let attachment = command[field]
        .as_str()
        .filter(|text| text.len() > 32 * 1024);
    if count + usize::from(attachment.is_some()) > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return Err((
            "conversation_filesystem_references_invalid",
            "A message can contain at most eight filesystem references, including long text.",
        ));
    }
    Ok(attachment)
}

/// Session identities are opaque SQLite TEXT keys. Filesystem consumers derive
/// their own portable directory names from the full key.
pub fn valid_session_identity(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

pub fn valid_logical_path(value: &str) -> bool {
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') || value.contains('\\') {
        return false;
    }
    value == "."
        || !value.starts_with('/')
            && !value.ends_with('/')
            && value
                .split('/')
                .all(|segment| !segment.is_empty() && !matches!(segment, "." | ".."))
}

pub fn valid_media_type(value: &str) -> bool {
    let Some((kind, subtype)) = value.split_once('/') else {
        return false;
    };
    !kind.is_empty()
        && !subtype.is_empty()
        && value.len() <= 128
        && kind.chars().chain(subtype.chars()).all(|character| {
            character.is_ascii_alphanumeric()
                || matches!(
                    character,
                    '!' | '#' | '$' | '&' | '^' | '_' | '.' | '+' | '-'
                )
        })
}

pub fn valid_plugin_uri(value: &str) -> bool {
    let Some(identity) = value.strip_prefix("plugin://") else {
        return false;
    };
    let Some((name, source)) = identity.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !source.is_empty()
        && !name.contains('@')
        && name.chars().chain(source.chars()).all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_text_attachment_uses_the_utf8_size_and_remaining_capacity() {
        let mut input =
            json!({"text":"文".repeat(10922) + "aa", "filesystemReferences": vec![json!({}); 8]});
        assert_eq!(message_text_attachment(&input, "text"), Ok(None));
        input["text"] = json!("文".repeat(10923));
        assert_eq!(
            message_text_attachment(&input, "text").unwrap_err().0,
            "conversation_filesystem_references_invalid"
        );
        input["filesystemReferences"].as_array_mut().unwrap().pop();
        assert_eq!(
            message_text_attachment(&input, "text").unwrap(),
            input["text"].as_str()
        );
        input["filesystemReferences"] = json!(null);
        assert_eq!(
            message_text_attachment(&input, "text").unwrap_err().0,
            "filesystem_reference_invalid"
        );
    }
}
