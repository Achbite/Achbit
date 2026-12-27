//! Input bounds and output helpers shared by native operations.
use crate::protocol::{ToolError, ToolResult};
use serde_json::{Map, Value};

pub(crate) fn input_object<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> ToolResult<&'a Map<String, Value>> {
    let object = value
        .as_object()
        .ok_or_else(|| ToolError::new("tool_input_invalid", "tool input must be an object"))?;
    if let Some(field) = object
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(ToolError::new(
            "tool_input_invalid",
            format!("unsupported tool input field: {field}"),
        ));
    }
    Ok(object)
}

pub(crate) fn required_string(object: &Map<String, Value>, field: &str) -> ToolResult<String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::new("tool_input_invalid", format!("{field} is required")))
}

pub(crate) fn optional_string(
    object: &Map<String, Value>,
    field: &str,
) -> ToolResult<Option<String>> {
    match object.get(field) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| Some(value.to_string()))
            .ok_or_else(|| ToolError::new("tool_input_invalid", format!("{field} must be text"))),
    }
}

pub(crate) fn optional_u64(
    object: &Map<String, Value>,
    field: &str,
    default: u64,
    minimum: u64,
    maximum: u64,
) -> ToolResult<u64> {
    let value = match object.get(field) {
        None => default,
        Some(value) => value.as_u64().ok_or_else(|| {
            ToolError::new("tool_input_invalid", format!("{field} must be an integer"))
        })?,
    };
    if !(minimum..=maximum).contains(&value) {
        return Err(ToolError::new(
            "tool_input_invalid",
            format!("{field} must be between {minimum} and {maximum}"),
        ));
    }
    Ok(value)
}

pub(crate) fn limit_text(value: &str, max_bytes: usize) -> (&str, bool) {
    if value.len() <= max_bytes {
        return (value, false);
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (&value[..end], true)
}
