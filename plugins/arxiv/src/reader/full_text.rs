use super::{lookup, source};
use crate::{http_get, limit_text, now_millis, optional_u64, response_text, ToolError, ToolResult};
use fs2::FileExt;
use htmd::{Element, HtmlToMarkdown};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};

mod tables;

// Older HTML caches lost table columns. PDF text and pagination are unchanged.
const HTML_REVISION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Block {
    label: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Paper {
    id: String,
    format: String,
    source_url: String,
    blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    html_revision: Option<u32>,
    #[serde(skip)]
    refresh_error: Option<ToolError>,
}

impl Paper {
    fn legacy_html_revision(&self) -> Option<u32> {
        let revision = self.html_revision.unwrap_or_default();
        (self.format == "html" && revision < HTML_REVISION).then_some(revision)
    }
}

fn cache_error(e: impl std::fmt::Display) -> ToolError {
    ToolError::new("arxiv_cache_unavailable", e.to_string())
}

fn stale_cursor() -> ToolError {
    ToolError::new(
        "arxiv_cursor_stale",
        "The previous HTML rendering is unavailable. Restart the section at offset zero without htmlRevision.",
    )
}

// Only the article is evidence. Abstract and error pages may also return HTTP 200.
fn html_blocks(html: &str) -> ToolResult<Option<Vec<Block>>> {
    let article = Arc::new(Mutex::new(None));
    let captured = article.clone();
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec![
            "head", "script", "style", "nav", "footer", "noscript", "form", "svg", "iframe",
        ])
        .add_handler(vec!["th", "td", "tr", "table"], tables::handler())
        .add_handler(vec!["article"], move |e: Element| {
            if e.attrs.iter().any(|a| {
                a.name.local.as_ref() == "class"
                    && a.value
                        .split_ascii_whitespace()
                        .any(|v| v == "ltx_document")
            }) {
                *captured.lock().expect("HTML article") = Some(e.content.to_owned());
            }
            None
        })
        .add_handler(vec!["math"], |e: Element| {
            e.attrs
                .iter()
                .find(|a| a.name.local.as_ref() == "alttext")
                .map(|a| format!(" {d}{}{d} ", a.value, d = '$'))
                .or_else(|| Some(e.content.to_owned()))
        })
        .build();
    converter
        .convert(html)
        .map_err(|e| ToolError::new("arxiv_html_invalid", e.to_string()))?;
    let Some(text): Option<String> = article.lock().expect("HTML article").take() else {
        return Ok(None);
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    let mut current = Block {
        label: "Article".into(),
        text: String::new(),
    };
    for line in text.lines() {
        let heading = line.trim_start_matches('#');
        if line.starts_with('#') && heading.starts_with(' ') {
            if !current.text.trim().is_empty() {
                blocks.push(current);
            }
            current = Block {
                label: heading.trim().to_owned(),
                text: String::new(),
            };
        }
        current.text.push_str(line);
        current.text.push('\n');
    }
    if !current.text.trim().is_empty() {
        blocks.push(current);
    }
    Ok(Some(blocks))
}

fn fetch(id: &str) -> ToolResult<Paper> {
    fetch_with(id, |url, limit| http_get(url, limit, Vec::new()))
}

fn fetch_with(
    id: &str,
    mut get: impl FnMut(Url, usize) -> ToolResult<crate::HttpResponse>,
) -> ToolResult<Paper> {
    let html = format!("https://arxiv.org/html/{id}");
    let url =
        |s: &str| Url::parse(s).map_err(|e| ToolError::new("arxiv_url_invalid", format!("{e}")));
    match get(url(&html)?, 16 * 1024 * 1024) {
        Ok(reply) => {
            if let Some(blocks) = html_blocks(response_text(&reply)?)? {
                return Ok(Paper {
                    id: id.to_string(),
                    format: "html".into(),
                    source_url: html,
                    blocks,
                    html_revision: Some(HTML_REVISION),
                    refresh_error: None,
                });
            }
        }
        Err(e) if matches!(e.http_status, Some(404 | 410)) => {}
        Err(e) => return Err(e),
    }
    let pdf = format!("https://arxiv.org/pdf/{id}");
    let reply = get(url(&pdf)?, 16 * 1024 * 1024)?;
    if !reply.body.starts_with(b"%PDF-") {
        return Err(ToolError::new(
            "arxiv_pdf_invalid",
            "arXiv returned a non-PDF response",
        ));
    }
    let mut pages = Vec::new();
    crate::pages::visit_pages(&reply.body, 0..usize::MAX, |_, text| pages.push(text))
        .map_err(|message| ToolError::new("arxiv_pdf_extract_failed", message))?;
    if pages.iter().all(|page| page.trim().is_empty()) {
        return Err(ToolError::new(
            "arxiv_pdf_needs_ocr",
            format!("No readable text layer in {pdf}"),
        ));
    }
    Ok(Paper {
        id: id.to_string(),
        format: "pdf".into(),
        source_url: pdf,
        html_revision: None,
        refresh_error: None,
        blocks: pages
            .into_iter()
            .enumerate()
            .map(|(i, text)| Block {
                label: format!("Page {}", i + 1),
                text,
            })
            .collect(),
    })
}

fn load(
    id: &str,
    dir: Option<&Path>,
    continuing: bool,
    fetch: impl FnOnce(&str) -> ToolResult<Paper>,
) -> ToolResult<Paper> {
    let Some(dir) = dir else { return fetch(id) };
    let key = id.replace('/', "_");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(format!("{key}.lock")))
        .map_err(cache_error)?;
    FileExt::lock_exclusive(&lock).map_err(cache_error)?;
    let path = dir.join(format!("{key}.json"));
    let cached: Option<Paper> = match std::fs::File::open(&path) {
        Ok(file) => Some(serde_json::from_reader(file).map_err(cache_error)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(cache_error(e)),
    };
    let paper = if let Some(mut old) = cached {
        if old.id != id || old.blocks.is_empty() || !matches!(old.format.as_str(), "html" | "pdf") {
            return Err(cache_error("Invalid cached paper identity or content"));
        }
        if continuing || old.legacy_html_revision().is_none() {
            return Ok(old);
        }
        match fetch(id) {
            Ok(fresh) => fresh,
            Err(error)
                if matches!(
                    error.code,
                    "network_request_failed" | "network_response_read_failed"
                ) =>
            {
                // Leave the file unmodified so a later online read can repair it.
                old.refresh_error = Some(error);
                return Ok(old);
            }
            Err(error) => return Err(error),
        }
    } else {
        fetch(id)?
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(cache_error)?;
    serde_json::to_writer(&mut tmp, &paper).map_err(cache_error)?;
    tmp.persist(path).map_err(cache_error)?;
    Ok(paper)
}

fn excerpt(paper: &Paper, obj: &Map<String, Value>) -> ToolResult<Value> {
    let (key, other) = if paper.format == "pdf" {
        ("page", "section")
    } else {
        ("section", "page")
    };
    if obj.contains_key(other) {
        return Err(ToolError::new(
            "tool_input_invalid",
            format!("Use {key} for the {} source", paper.format),
        ));
    }
    let index = optional_u64(obj, key, 1, 1, paper.blocks.len() as u64)? as usize - 1;
    let block = &paper.blocks[index];
    let offset = optional_u64(obj, "offset", 0, 0, block.text.len() as u64)? as usize;
    let remainder = block.text.get(offset..).ok_or_else(|| {
        ToolError::new(
            "tool_input_invalid",
            "Offset must be a UTF-8 character boundary",
        )
    })?;
    let budget = optional_u64(obj, "maxBytes", 24_576, 1_024, 131_072)? as usize;
    let (content, partial) = limit_text(remainder, budget);
    let next = if partial {
        Some((index, offset + content.len()))
    } else if index + 1 < paper.blocks.len() {
        Some((index + 1, 0))
    } else {
        None
    };
    let next =
        next.map(|(i, offset)| json!({"id":paper.id,"view":"fullText",(key):i+1,"offset":offset}));
    let mut result = json!({"backendId":"arxiv","view":"fullText","arxivId":paper.id,"format":paper.format,
        "sourceUrl":paper.source_url,"location":block.label,(key):index+1, "offset":offset,"text":content,
        "textAvailable":!block.text.trim().is_empty(),"totalParts":paper.blocks.len(),"next":next,"retrievedAtMs":now_millis()?});
    if let Some(revision) = paper.legacy_html_revision() {
        if !result["next"].is_null() {
            result["next"]["htmlRevision"] = json!(revision);
        }
        result["cacheWarning"] = json!({
            "message":"Older HTML conversion. Table labels or values may be missing. Read from offset zero without htmlRevision when online to refresh."
        });
        if let Some(error) = &paper.refresh_error {
            result["cacheWarning"]["refreshError"] =
                json!({"code":error.code, "message":error.message});
        }
    }
    if index == 0 && offset == 0 && key == "section" {
        // Navigation hints come from this rendering, including existing v2
        // cache files. Never rewrite evidence or shift continuation offsets.
        let mut remaining = if paper.html_revision == Some(HTML_REVISION) {
            32
        } else {
            0
        };
        result["sections"] = Value::Array(
            paper
                .blocks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let mut entry = json!({"section":i+1,"title":b.label});
                    if remaining > 0 {
                        let numbers = tables::caption_numbers(&b.text, remaining);
                        if !numbers.is_empty() {
                            remaining -= numbers.len();
                            entry["tables"] = json!(numbers);
                        }
                    }
                    entry
                })
                .collect(),
        );
    }
    Ok(result)
}

pub(super) fn read(
    id: &str,
    obj: &Map<String, Value>,
    context: Option<&Value>,
) -> ToolResult<Value> {
    let revision = if obj.contains_key("htmlRevision") {
        if !source::versioned(id)
            || !obj.contains_key("section")
            || !obj.contains_key("offset")
            || obj.contains_key("page")
        {
            return Err(ToolError::new(
                "tool_input_invalid",
                "Use htmlRevision only with a versioned HTML section continuation",
            ));
        }
        Some(optional_u64(obj, "htmlRevision", 0, 0, u32::MAX as u64)? as u32)
    } else {
        None
    };
    let pinned = if source::versioned(id) {
        id.to_string()
    } else {
        let (record, _) = lookup(id, context)?;
        record["arxivId"]
            .as_str()
            .filter(|v| source::versioned(v))
            .ok_or_else(|| {
                ToolError::new(
                    "arxiv_version_missing",
                    "arXiv did not identify the paper version",
                )
            })?
            .to_string()
    };
    let cache = context
        .and_then(|v| v.pointer("/achbit/arxivPaperCache"))
        .and_then(Value::as_str)
        .map(Path::new);
    // A legacy next can point at offset zero of the following section.
    // Fetching again cannot recover the old conversion if it was replaced.
    let paper = if let Some(expected) = revision {
        let paper = load(&pinned, cache, true, |_| Err(stale_cursor()))?;
        if paper.legacy_html_revision() != Some(expected) {
            return Err(stale_cursor());
        }
        paper
    } else {
        let continuing = obj
            .get("offset")
            .and_then(Value::as_u64)
            .is_some_and(|offset| offset != 0);
        load(&pinned, cache, continuing, fetch)?
    };
    excerpt(&paper, obj)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_the_article_and_pins_continuations_inside_a_long_section() {
        let text = "量".repeat(900);
        let html = format!("<nav>menu</nav><article class='ltx_document'><h2>Methods</h2><p>{text}</p><math alttext='x+y'>wrong</math><h2>Results</h2>last</article>");
        let blocks = html_blocks(&html).unwrap().unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].text.contains("x+y"));
        assert!(!blocks[0].text.contains("menu"));
        let paper = Paper {
            id: "1706.03762v7".into(),
            format: "html".into(),
            source_url: "https://arxiv.org/html/1706.03762v7".into(),
            blocks,
            html_revision: Some(HTML_REVISION),
            refresh_error: None,
        };
        let first = excerpt(&paper, json!({"maxBytes":1024}).as_object().unwrap()).unwrap();
        assert_eq!(first["next"]["section"], 1);
        assert!(first["next"].get("htmlRevision").is_none());
        let more = excerpt(&paper, first["next"].as_object().unwrap()).unwrap();
        assert_eq!(
            format!(
                "{}{}",
                first["text"].as_str().unwrap(),
                more["text"].as_str().unwrap()
            ),
            paper.blocks[0].text
        );
        assert_eq!(more["next"]["section"], 2);
        assert!(html_blocks("<h1>Abstract only</h1>").unwrap().is_none());
    }

    const PAPER_ID: &str = "1706.03762v7";

    fn legacy_cache(dir: &Path) -> std::path::PathBuf {
        let path = dir.join(format!("{PAPER_ID}.json"));
        let cached = json!({
            "id":PAPER_ID, "format":"html", "source_url":format!("https://arxiv.org/html/{PAPER_ID}"),
            "blocks":[{"label":"Results","text":"old text | 28.1% |"}]
        });
        std::fs::write(&path, serde_json::to_vec(&cached).unwrap()).unwrap();
        path
    }

    #[test]
    fn concurrent_readers_refresh_legacy_html_once_and_reuse_the_new_conversion() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let path = legacy_cache(dir.path());
        let requests = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            for _ in 0..4 {
                threads.spawn(|| {
                    let paper = load(PAPER_ID, Some(dir.path()), false, |id| {
                        fetch_with(id, |url, _| {
                            requests.fetch_add(1, Ordering::SeqCst);
                            assert_eq!(url.as_str(), format!("https://arxiv.org/html/{PAPER_ID}"));
                            Ok(crate::HttpResponse {
                                body: b"<article class='ltx_document'><table><tr><th>Github</th><td>28.1%</td><td>66.9%</td></tr></table></article>".to_vec(),
                                final_url: url.to_string(),
                                headers: Default::default(),
                            })
                        })
                    }).unwrap();
                    assert!(paper.blocks[0].text.contains("| Github | 28.1% | 66.9% |"));
                    assert!(paper.refresh_error.is_none());
                });
            }
        });
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["html_revision"], HTML_REVISION);
        assert_eq!(saved["id"], PAPER_ID);
        assert!(!saved["blocks"][0]["text"]
            .as_str()
            .unwrap()
            .contains("old text"));
    }

    #[test]
    fn offline_legacy_text_is_marked_and_retryable_without_masking_access_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = legacy_cache(dir.path());
        let bytes = std::fs::read(&path).unwrap();
        let old = load(PAPER_ID, Some(dir.path()), false, |_| {
            Err(ToolError::new("network_request_failed", "offline"))
        })
        .unwrap();
        let result = excerpt(&old, &Map::new()).unwrap();
        assert_eq!(result["text"], "old text | 28.1% |");
        assert!(result["sections"][0].get("tables").is_none());
        assert_eq!(result["cacheWarning"]["refreshError"]["message"], "offline");
        let denied = load(PAPER_ID, Some(dir.path()), false, |_| {
            let mut error = ToolError::new("network_response_failed", "forbidden");
            error.http_status = Some(403);
            Err(error)
        });
        assert_eq!(denied.err().unwrap().http_status, Some(403));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn resumes_the_original_bytes_of_a_legacy_section_without_mixing_renderings() {
        let dir = tempfile::tempdir().unwrap();
        let path = legacy_cache(dir.path());
        let original = std::fs::read(&path).unwrap();
        let context = json!({"achbit":{"arxivPaperCache":dir.path()}});
        let result = read(
            PAPER_ID,
            json!({"offset":4}).as_object().unwrap(),
            Some(&context),
        )
        .unwrap();
        assert_eq!(result["text"], "text | 28.1% |");
        assert!(result["cacheWarning"]["message"].is_string());
        assert!(result["cacheWarning"].get("refreshError").is_none());
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn rejects_an_offline_continuation_after_another_reader_refreshes_the_html() {
        let dir = tempfile::tempdir().unwrap();
        let path = legacy_cache(dir.path());
        let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy["blocks"][0]["text"] = json!(format!("{}tail", "x".repeat(1024)));
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let context = json!({"achbit":{"arxivPaperCache":dir.path()}});
        let offline = load(PAPER_ID, Some(dir.path()), false, |_| {
            Err(ToolError::new("network_request_failed", "offline"))
        })
        .unwrap();
        let first = excerpt(&offline, json!({"maxBytes":1024}).as_object().unwrap()).unwrap();
        let resume = || super::super::call("read", &first["next"], Some(&context));
        assert_eq!(first["next"]["offset"], 1024);
        assert_eq!(resume().unwrap()["text"], "tail");

        // 1024 is valid in both renderings, but no longer refers to the same text.
        load(PAPER_ID, Some(dir.path()), false, |id| {
            fetch_with(id, |url, _| {
                let html = format!(
                    "<article class='ltx_document'>{}new tail</article>",
                    "y".repeat(1024)
                );
                Ok(crate::HttpResponse {
                    body: html.into_bytes(),
                    final_url: url.to_string(),
                    headers: Default::default(),
                })
            })
        })
        .unwrap();
        let error = resume().unwrap_err();
        assert_eq!(error.code, "arxiv_cursor_stale");
        assert!(error.message.contains("offset zero"));
        assert_eq!(first["next"]["htmlRevision"], 0);
        let restarted = read(PAPER_ID, &Map::new(), Some(&context)).unwrap();
        assert!(restarted["text"].as_str().unwrap().starts_with('y'));
        assert!(restarted.get("cacheWarning").is_none());
    }

    fn sample_pdf() -> Vec<u8> {
        use pdf_extract::{dictionary, Document, Object, Stream};

        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
        });
        let resources = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font }
        });
        let mut kids = Vec::new();
        for label in ["FIRST", "SECOND"] {
            let commands = format!("BT /F1 12 Tf 10 50 Td ({label}) Tj ET");
            let stream = doc.add_object(Stream::new(dictionary! {}, commands.into_bytes()));
            kids.push(Object::Reference(doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages, "Contents" => stream, "Resources" => resources,
                "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()]
            })));
        }
        doc.objects.insert(
            pages,
            dictionary! { "Type" => "Pages", "Count" => 2, "Kids" => kids }.into(),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn missing_article_falls_back_to_versioned_pdf_with_page_continuation() {
        let mut urls = Vec::new();
        let paper = fetch_with("1706.03762v7", |url, limit| {
            assert_eq!(limit, 16 * 1024 * 1024);
            urls.push(url.to_string());
            let body = match url.path() {
                "/html/1706.03762v7" => b"<h1>Abstract only</h1>".to_vec(),
                "/pdf/1706.03762v7" => sample_pdf(),
                _ => panic!("unexpected request {url}"),
            };
            Ok(crate::HttpResponse {
                body,
                final_url: url.to_string(),
                headers: Default::default(),
            })
        })
        .unwrap();
        assert_eq!(
            urls,
            [
                "https://arxiv.org/html/1706.03762v7",
                "https://arxiv.org/pdf/1706.03762v7"
            ]
        );
        let first = excerpt(&paper, &Map::new()).unwrap();
        assert_eq!(first["sourceUrl"], urls[1]);
        assert_eq!(first["format"], "pdf");
        assert!(first["text"].as_str().unwrap().contains("FIRST"));
        assert_eq!(first["next"]["page"], 2);
        assert!(first["next"].get("htmlRevision").is_none());
        let second = excerpt(&paper, first["next"].as_object().unwrap()).unwrap();
        assert!(second["text"].as_str().unwrap().contains("SECOND"));
        assert!(second["next"].is_null());
    }

    #[test]
    fn authorization_error_never_triggers_a_second_request() {
        let mut attempts = 0;
        let result = fetch_with("1706.03762v7", |_, _| {
            attempts += 1;
            let mut error = ToolError::new("network_response_failed", "request rejected");
            error.http_status = Some(403);
            Err(error)
        });
        assert_eq!(attempts, 1);
        assert_eq!(result.err().unwrap().http_status, Some(403));
    }
}
