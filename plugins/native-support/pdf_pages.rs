use std::ops::Range;

/// The upstream by-pages shortcut treats the first page error as end of document.
pub(super) fn visit_pages(
    bytes: &[u8],
    range: Range<usize>,
    mut accept: impl FnMut(u32, String),
) -> Result<usize, String> {
    // The parser can panic on malformed page objects. Its state stays inside this
    // boundary; only the current page number survives to identify the failure.
    let mut page = None;
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut document =
            pdf_extract::Document::load_mem(bytes).map_err(|error| error.to_string())?;
        if document.is_encrypted() {
            document.decrypt("").map_err(|error| error.to_string())?;
        }
        let page_numbers = document.get_pages();
        let count = page_numbers.len();
        for number in page_numbers.into_keys().skip(range.start).take(range.len()) {
            page = Some(number);
            let mut text = String::new();
            pdf_extract::output_doc_page(
                &document,
                &mut pdf_extract::PlainTextOutput::new(&mut text),
                number,
            )
            .map_err(|error| error.to_string())?;
            accept(number, text);
        }
        Ok(count)
    }))
    .unwrap_or_else(|panic| {
        let reason = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("The PDF parser could not decode the document");
        Err(reason.to_owned())
    });
    decoded.map_err(|error| match page {
        Some(number) => format!("Page {number}: {error}"),
        None => error,
    })
}
