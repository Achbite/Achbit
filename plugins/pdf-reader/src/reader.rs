use crate::pages::visit_pages;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

#[derive(Debug)]
pub(super) struct ReaderError {
    pub(super) code: &'static str,
    pub(super) message: String,
}

impl ReaderError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

const MAX_PDF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PDF_PAGES: usize = 50;
const MAX_OUTPUT_BYTES: usize = 128 * 1024;

pub(super) fn call(
    name: &str,
    input: &Value,
    metadata: Option<&Value>,
) -> Result<Value, ReaderError> {
    if name != "read" {
        return Err(ReaderError::new(
            "tool_not_found",
            format!("PDF plugin does not provide {name}"),
        ));
    }
    read(input, metadata)
}

fn read(input: &Value, metadata: Option<&Value>) -> Result<Value, ReaderError> {
    let object = input
        .as_object()
        .ok_or_else(|| ReaderError::new("tool_input_invalid", "tool input must be an object"))?;
    if let Some(field) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "path" | "startPage" | "endPage"))
    {
        return Err(ReaderError::new(
            "tool_input_invalid",
            format!("unsupported tool input field: {field}"),
        ));
    }
    let logical_path = object
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| ReaderError::new("tool_input_invalid", "path is required"))?;
    let page_number = |field: &str| {
        object
            .get(field)
            .map(|value| {
                let page = value.as_u64().ok_or_else(|| {
                    ReaderError::new("tool_input_invalid", format!("{field} must be an integer"))
                })?;
                if page == 0 || page > usize::MAX as u64 {
                    return Err(ReaderError::new(
                        "tool_input_invalid",
                        format!("{field} must be between 1 and {}", usize::MAX),
                    ));
                }
                Ok(page as usize)
            })
            .transpose()
    };
    let requested_start = page_number("startPage")?.unwrap_or(1);
    let requested_end = page_number("endPage")?;
    if requested_end.is_some_and(|end| end < requested_start) {
        return Err(ReaderError::new(
            "tool_input_invalid",
            "endPage must be greater than or equal to startPage",
        ));
    }
    let binding = metadata
        .and_then(|value| value.get("achbit"))
        .and_then(Value::as_object)
        .ok_or_else(|| {
            ReaderError::new(
                "workspace_binding_required",
                "PDF reads require a Kernel-prepared workspace binding",
            )
        })?;
    let workspace_id = binding
        .get("workspaceId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ReaderError::new("workspace_binding_invalid", "workspaceId is missing"))?;
    let resolved_targets = binding
        .get("resolvedWorkspaceTargets")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ReaderError::new(
                "workspace_binding_invalid",
                "resolved workspace targets are missing",
            )
        })?;
    if resolved_targets.len() != 1 {
        return Err(ReaderError::new(
            "workspace_binding_invalid",
            "PDF reads require exactly one resolved workspace target",
        ));
    }
    let target = resolved_targets[0]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ReaderError::new("workspace_binding_invalid", "resolved target is invalid")
        })?;
    let target = Path::new(target);
    let metadata = std::fs::metadata(target)
        .map_err(|error| ReaderError::new("pdf_read_failed", format!("read metadata: {error}")))?;
    if !metadata.is_file() {
        return Err(ReaderError::new(
            "pdf_target_invalid",
            "PDF target is not a file",
        ));
    }
    let too_large = || {
        ReaderError::new(
            "pdf_target_too_large",
            format!("PDF exceeds {MAX_PDF_BYTES} bytes"),
        )
    };
    if metadata.len() > MAX_PDF_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    std::fs::File::open(target)
        .and_then(|file| file.take(MAX_PDF_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| ReaderError::new("pdf_read_failed", error.to_string()))?;
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(too_large());
    }
    let start = requested_start - 1;
    let requested_end = requested_end.unwrap_or(usize::MAX);
    let range_end = requested_end.min(start.saturating_add(MAX_PDF_PAGES));
    let mut output = PageText::default();
    let total_pages = visit_pages(&bytes, start..range_end, |number, text| {
        output.push(number, &text)
    })
    .map_err(|message| ReaderError::new("pdf_extract_failed", message))?;
    if total_pages == 0 {
        return Err(ReaderError::new(
            "pdf_page_range_invalid",
            "PDF contains no readable pages",
        ));
    }
    if requested_start > total_pages {
        return Err(ReaderError::new(
            "pdf_page_range_invalid",
            format!("startPage {requested_start} exceeds PDF page count {total_pages}"),
        ));
    }
    let end = start + output.pages;
    let mut result = json!({
        "workspaceId": workspace_id,
        "path": logical_path,
        "adapter": "pdf_extract",
        "startPage": start + 1,
        "endPage": end,
        "totalPages": total_pages,
        "text": output.text,
        "truncatedPages": end < requested_end.min(total_pages),
        "hasMorePages": end < total_pages,
        "truncatedOutput": output.first_incomplete_page.is_some(),
        "sizeBytes": bytes.len()
    });
    if let Some(page) = output.first_incomplete_page {
        result["firstIncompletePage"] = json!(page);
    }
    Ok(result)
}

fn limit_text(value: &str, max_bytes: usize) -> (&str, bool) {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (&value[..end], end != value.len())
}

/// The local reader returns a bounded UTF-8 prefix. Continue parsing requested
/// pages after truncation so a later page error is still attributed correctly.
#[derive(Default)]
struct PageText {
    text: String,
    pages: usize,
    first_incomplete_page: Option<u32>,
}

impl PageText {
    fn push(&mut self, number: u32, text: &str) {
        self.pages += 1;
        if self.first_incomplete_page.is_some() {
            return;
        }
        let heading = format!("\n--- page {number} ---\n");
        for part in [heading.as_str(), text] {
            let (prefix, truncated) = limit_text(part, MAX_OUTPUT_BYTES - self.text.len());
            self.text.push_str(prefix);
            if truncated {
                self.first_incomplete_page = Some(number);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_extract::{dictionary, Document, Object};

    #[test]
    fn bounded_output_is_the_same_unicode_prefix_across_pages() {
        let first = "文".repeat(MAX_OUTPUT_BYTES / 3 + 1);
        let joined = format!("\n--- page 9 ---\n{first}\n--- page 10 ---\nlast");
        let mut output = PageText::default();
        output.push(9, &first);
        output.push(10, "last");
        assert_eq!(output.pages, 2);
        assert_eq!(
            (output.text.as_str(), output.first_incomplete_page.is_some()),
            limit_text(&joined, MAX_OUTPUT_BYTES)
        );
        assert_eq!(output.first_incomplete_page, Some(9));
    }

    #[test]
    fn local_read_reports_the_failed_page_instead_of_returning_a_short_document() {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let mut kids = Vec::new();
        for number in 1..=3 {
            let mut page = dictionary! { "Type" => "Page", "Parent" => pages };
            if number != 2 {
                page.set("MediaBox", vec![0.into(), 0.into(), 100.into(), 100.into()]);
            }
            kids.push(Object::Reference(doc.add_object(page)));
        }
        doc.objects.insert(
            pages,
            dictionary! {
                "Type" => "Pages", "Count" => 3, "Kids" => kids
            }
            .into(),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paper.pdf");
        doc.save(&path).unwrap();
        let context = json!({"achbit": {"workspaceId":"test", "resolvedWorkspaceTargets":[path]}});
        let error = call(
            "read",
            &json!({"path":"paper.pdf","startPage":1,"endPage":3}),
            Some(&context),
        )
        .unwrap_err();
        assert_eq!(error.code, "pdf_extract_failed");
        assert!(error.message.contains("Page 2"), "{}", error.message);
        assert!(error.message.contains("MediaBox"), "{}", error.message);
        let named = call(
            "read",
            &json!({"path":" paper.pdf ", "startPage":1, "endPage":1}),
            Some(&context),
        )
        .unwrap();
        assert_eq!(named["path"], " paper.pdf ");
        for number in [1, 3] {
            let output = call(
                "read",
                &json!({"path":"paper.pdf", "startPage":number, "endPage":number}),
                Some(&context),
            )
            .unwrap();
            assert_eq!(output["totalPages"], 3);
            assert_eq!(output["startPage"], number);
            assert_eq!(output["endPage"], number);
        }
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    #[test]
    fn logical_paths_cannot_replace_a_kernel_binding() {
        let input = json!({"path":"ignored.pdf"});
        assert_eq!(
            call("read", &input, None).unwrap_err().code,
            "workspace_binding_required"
        );
        for targets in [json!([]), json!(["a", "b"]), json!([""])] {
            let context = json!({"achbit":{"workspaceId":"w","resolvedWorkspaceTargets":targets}});
            assert_eq!(
                call("read", &input, Some(&context)).unwrap_err().code,
                "workspace_binding_invalid"
            );
        }
        for input in [
            json!({"path":"a", "startPage":0}),
            json!({"path":"a", "endPage":1, "startPage":2}),
            json!({"path":"a", "extra":true}),
        ] {
            assert_eq!(
                call("read", &input, None).unwrap_err().code,
                "tool_input_invalid"
            );
        }
    }
}
