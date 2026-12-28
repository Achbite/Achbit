//! Render complete Markdown blocks in the interactive CLI.
use crossterm::style::{Attribute, Attributes};
use pulldown_cmark::{Alignment, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use std::mem::take;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Keep wrapping semantics independent of the color or weight of a nested span.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Span {
    Text,
    Marker,
    Code,
    Link,
    Destination,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    span: Span,
    attrs: Attributes,
}

impl Style {
    const fn for_span(self, span: Span) -> Self {
        Self { span, ..self }
    }

    const fn with(self, attr: Attribute) -> Self {
        Self {
            attrs: self.attrs.with(attr),
            ..self
        }
    }

    fn keep_together(self) -> bool {
        matches!(self.span, Span::Link | Span::Destination | Span::Code)
    }
}

const PLAIN: Style = Style {
    span: Span::Text,
    attrs: Attributes::none(),
};
const MUTED: Style = PLAIN.for_span(Span::Marker);
const STRONG: Style = PLAIN.with(Attribute::Bold);
const TITLE: Style = STRONG;
const HEADER: Style = STRONG.with(Attribute::Italic);
const CODE: Style = PLAIN.for_span(Span::Code);
const LINK: Style = PLAIN.for_span(Span::Link).with(Attribute::Underlined);
const DESTINATION: Style = PLAIN.for_span(Span::Destination);
const BULLET: Style = MUTED;

fn paint(text: &str, style: Style, color: bool) -> String {
    if !color || style == PLAIN || text.is_empty() {
        return text.to_owned();
    }
    let foreground = match style.span {
        Span::Text => None,
        Span::Marker => Some("38;5;245"),
        Span::Code => Some("38;2;155;199;157"),
        Span::Link => Some("38;2;151;183;217"),
        Span::Destination => Some(crate::chat_style::SECONDARY),
    };
    let mut result = String::with_capacity(text.len() + 30);
    result.push_str("\x1b[");
    let attrs = [
        (Attribute::Bold, "1"),
        (Attribute::Italic, "3"),
        (Attribute::Underlined, "4"),
        (Attribute::CrossedOut, "9"),
    ];
    let effects = attrs
        .into_iter()
        .filter_map(|(attr, code)| style.attrs.has(attr).then_some(code));
    for (i, code) in effects.chain(foreground).enumerate() {
        if i > 0 {
            result.push(';');
        }
        result.push_str(code);
    }
    result.push('m');
    result.push_str(text);
    result.push_str("\x1b[0m");
    result
}

#[derive(Default)]
struct Line(Vec<(Style, String)>);

impl Line {
    fn push(&mut self, style: Style, text: &str) {
        // Strip controls after parsing too, since Markdown entities may decode to ESC.
        let mut clean = text.replace('\t', "    ");
        clean.retain(|c| !c.is_control());
        if let Some((_, last)) = self
            .0
            .last_mut()
            .filter(|(previous, _)| *previous == style && !style.keep_together())
        {
            last.push_str(&clean);
        } else {
            self.0.push((style, clean));
        }
    }

    fn width(&self) -> usize {
        self.0.iter().map(|(_, s)| s.width()).sum()
    }

    // Apply color after measuring; each wrapped fragment closes its own style.
    fn wrap(self, width: usize, color: bool) -> Vec<(String, usize)> {
        let mut rows = Vec::new();
        let mut line = String::new();
        let mut used = 0;
        for (style, text) in self.0 {
            // Keep a URL or inline command intact when it fits on a fresh line.
            let mut text = text.as_str();
            if style.keep_together() && used > 0 && used + text.width() > width {
                let next = if style.span != Span::Code {
                    text.trim_start()
                } else {
                    text
                };
                if next.width() <= width {
                    rows.push((take(&mut line), used));
                    used = 0;
                    text = next;
                }
            }
            let mut start = 0;
            for (i, symbol) in text.grapheme_indices(true) {
                if used + symbol.width() > width && used > 0 {
                    line.push_str(&paint(&text[start..i], style, color));
                    rows.push((take(&mut line), used));
                    used = 0;
                    start = i;
                }
                used += symbol.width();
            }
            line.push_str(&paint(&text[start..], style, color));
        }
        rows.push((line, used));
        rows
    }
}

pub(super) fn render(text: &str, cols: usize, first: bool, color: bool) -> String {
    let indent = if cols >= 4 { "  " } else { "" };
    let width = cols.saturating_sub(indent.len()).max(2);
    let mut output = Vec::new();
    let mut line = Line::default();
    let mut styles = vec![PLAIN];
    let mut lists = Vec::new();
    let mut links = Vec::new();
    let mut align = Vec::new();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let flush = |output: &mut Vec<String>, line: &mut Line| {
        output.extend(take(line).wrap(width, color).into_iter().map(|(s, _)| s));
    };
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    for event in Parser::new_ext(text, options) {
        let style = *styles.last().unwrap();
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let heading = match level {
                    HeadingLevel::H1 => TITLE.with(Attribute::Underlined),
                    HeadingLevel::H2 => TITLE,
                    HeadingLevel::H3 => HEADER,
                    _ => PLAIN.with(Attribute::Italic),
                };
                styles.push(heading);
                line.push(heading, &format!("{} ", "#".repeat(level as usize)));
            }
            Event::Start(Tag::Strong) => styles.push(style.with(Attribute::Bold)),
            Event::Start(Tag::Emphasis) => styles.push(style.with(Attribute::Italic)),
            Event::Start(Tag::Strikethrough) => styles.push(style.with(Attribute::CrossedOut)),
            Event::Start(Tag::CodeBlock(_)) => styles.push(PLAIN),
            Event::Start(
                Tag::Link {
                    link_type,
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type,
                    dest_url,
                    ..
                },
            ) => {
                styles.push(Style {
                    attrs: style.attrs | LINK.attrs,
                    ..LINK
                });
                links.push(
                    (!matches!(link_type, LinkType::Autolink | LinkType::Email))
                        .then_some(dest_url),
                );
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                styles.pop();
                if let Some(Some(url)) = links.pop() {
                    line.push(DESTINATION, &format!(" ({url})"));
                }
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                styles.pop();
            }
            Event::Start(Tag::List(start)) => lists.push(start),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                if !line.0.is_empty() {
                    flush(&mut output, &mut line);
                }
                line.push(PLAIN, &"  ".repeat(lists.len().saturating_sub(1)));
                if let Some(Some(n)) = lists.last_mut() {
                    line.push(BULLET, &format!("{n}. "));
                    *n += 1;
                } else {
                    line.push(BULLET, "• ");
                }
            }
            Event::TaskListMarker(checked) => {
                line.push(BULLET, if checked { "[x] " } else { "[ ] " })
            }
            Event::Start(Tag::BlockQuote(_)) => line.push(MUTED, "│ "),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                for part in text.split_inclusive('\n') {
                    line.push(style, part);
                    if part.ends_with('\n') {
                        flush(&mut output, &mut line);
                    }
                }
            }
            Event::Code(text) => line.push(
                Style {
                    attrs: style.attrs,
                    ..CODE
                },
                &text,
            ),
            Event::SoftBreak | Event::HardBreak => flush(&mut output, &mut line),
            Event::Rule => output.push(paint(&"─".repeat(width), MUTED, color)),
            Event::End(
                end @ (TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Paragraph | TagEnd::Item),
            ) => {
                if matches!(end, TagEnd::Heading(_) | TagEnd::CodeBlock) {
                    styles.pop();
                }
                if !line.0.is_empty() {
                    flush(&mut output, &mut line);
                }
            }
            Event::Start(Tag::Table(columns)) => align = columns,
            Event::Start(Tag::TableHead) => styles.push(STRONG),
            Event::End(TagEnd::TableCell) => row.push(take(&mut line)),
            Event::End(end @ (TagEnd::TableHead | TagEnd::TableRow)) => {
                if end == TagEnd::TableHead {
                    styles.pop();
                }
                rows.push(take(&mut row));
            }
            Event::End(TagEnd::Table) => {
                output.extend(table(take(&mut rows), &align, width, color))
            }
            _ => {}
        }
    }
    if !line.0.is_empty() {
        flush(&mut output, &mut line);
    }
    for (i, row) in output.iter_mut().enumerate() {
        if i == 0 && first && !indent.is_empty() {
            row.insert_str(0, &paint("• ", MUTED, color));
        } else {
            row.insert_str(0, indent);
        }
    }
    output.join("\n")
}

fn table(rows: Vec<Vec<Line>>, align: &[Alignment], width: usize, color: bool) -> Vec<String> {
    let n = align.len();
    let gaps = n.saturating_sub(1) * 2;
    let mut output = Vec::new();
    if width < n * 4 + gaps {
        // Stack cells by row when even two CJK characters would not fit per column.
        for row in rows {
            if !output.is_empty() {
                output.push(paint(&"─".repeat(width), MUTED, color));
            }
            for cell in row {
                output.extend(cell.wrap(width, color).into_iter().map(|(s, _)| s));
            }
        }
        return output;
    }
    let mut widths = vec![2; n];
    for row in &rows {
        for (size, cell) in widths.iter_mut().zip(row) {
            *size = (*size).max(cell.width());
        }
    }
    // Allocate narrow columns first, leaving their unused space for longer values.
    let mut order = (0..n).collect::<Vec<_>>();
    order.sort_by_key(|&i| widths[i]);
    let mut left = width - gaps;
    for (pos, i) in order.into_iter().enumerate() {
        widths[i] = widths[i].min(left / (n - pos));
        left -= widths[i];
    }
    for (r, row) in rows.into_iter().enumerate() {
        let cells: Vec<_> = row
            .into_iter()
            .zip(&widths)
            .map(|(cell, &w)| cell.wrap(w, color))
            .collect();
        for y in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
            let mut line = String::new();
            for (i, cell) in cells.iter().enumerate() {
                if i > 0 {
                    line.push_str("  ");
                }
                let (s, used) = cell.get(y).map_or(("", 0), |(s, w)| (s.as_str(), *w));
                let pad = widths[i].saturating_sub(used);
                let before = match align[i] {
                    Alignment::Right => pad,
                    Alignment::Center => pad / 2,
                    _ => 0,
                };
                line.push_str(&" ".repeat(before));
                line.push_str(s);
                line.push_str(&" ".repeat(pad - before));
            }
            output.push(line.trim_end().to_owned());
        }
        if r == 0 {
            let rule = widths
                .iter()
                .map(|n| "─".repeat(*n))
                .collect::<Vec<_>>()
                .join("  ");
            output.push(paint(&rule, MUTED, color));
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn without_color(text: &str) -> String {
        let mut parts = text.split("\x1b[");
        let mut plain = parts.next().unwrap().to_string();
        for part in parts {
            let (sgr, rest) = part.split_once('m').unwrap();
            assert!(sgr.chars().all(|c| c.is_ascii_digit() || c == ';'));
            plain.push_str(rest);
        }
        plain
    }

    #[test]
    fn cli_tone_emphasis_keeps_default_ink_and_resets_on_every_line() {
        let text = "**第一行第二行**\n*建议* 与 ***重点*** 后续";
        let styled = render(text, 8, false, true);
        assert_eq!(without_color(&styled), render(text, 8, false, false));
        assert!(
            styled.starts_with("  \x1b[1m第一行\x1b[0m\n  \x1b[1m第二行\x1b[0m\n"),
            "{styled:?}"
        );
        assert!(!styled.contains("38;"));
        let wide = render(text, 80, false, true);
        assert!(wide.contains("\x1b[3m建议\x1b[0m 与 "));
        assert!(wide.contains("\x1b[1;3m重点\x1b[0m 后续"));
    }

    #[test]
    fn cli_tone_separates_link_labels_from_long_destinations_and_table_headers() {
        let source =
            "## 检查\n[**记录**](artifact://result)\n\n|测试|结果|\n|---|---|\n|读取|`ok`|";
        let styled = render(source, 60, false, true);
        assert_eq!(without_color(&styled), render(source, 60, false, false));
        assert!(styled.contains("\x1b[1m## 检查\x1b[0m"));
        assert!(styled.contains("\x1b[1m测试\x1b[0m"));
        assert!(styled.contains("\x1b[1;4;38;"));
        assert!(styled.contains("记录\x1b[0m\x1b[38;5;247m (artifact://result)\x1b[0m"));
    }

    #[test]
    fn headings_lists_and_links_keep_the_same_content_without_color() {
        let source = "## 目录\n### Files\n- **导出** `data.csv`\n- [项目](https://example.org/p)";
        let plain = render(source, 60, true, false);
        assert_eq!(
            plain,
            "• ## 目录\n  ### Files\n  • 导出 data.csv\n  • 项目 (https://example.org/p)"
        );
        let styled = render(source, 60, true, true);
        assert!(styled.contains("\x1b["));
        assert_eq!(without_color(&styled), plain);
        for (style, label) in [
            (TITLE, "## 目录"),
            (HEADER, "### Files"),
            (BULLET, "• "),
            (STRONG, "导出"),
            (CODE, "data.csv"),
            (LINK, "项目"),
        ] {
            assert!(styled.contains(&paint(label, style, true)), "{styled}");
        }
        assert_eq!(
            render("[![preview](x.png)](doc.md)", 60, false, false),
            "  preview (x.png) (doc.md)"
        );
        assert_eq!(
            render("[项目](https://example.org/p)", 27, false, false),
            "  项目\n  (https://example.org/p)"
        );
        assert_eq!(
            render("<https://example.org/p>", 60, false, false),
            "  https://example.org/p"
        );
    }

    #[test]
    fn tables_align_by_display_width_and_keep_all_cells_in_narrow_columns() {
        let table = "| Item | 数量 |\n|---|---:|\n| 短 | 12 |\n| Café | 3 |\n| 订单清单 | 456 |";
        let wide = render(table, 40, false, false);
        let lines = wide.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 5, "{wide}");
        assert!(lines[1].contains("──"));
        assert!(
            lines.iter().all(|line| line.width() == lines[0].width()),
            "{wide}"
        );
        for width in [6, 12, 30] {
            let narrow = render(table, width, false, true);
            let text = without_color(&narrow);
            assert!(text.lines().all(|line| line.width() <= width), "{text}");
            for c in "订单清单短123456".chars() {
                assert!(text.contains(c), "{text}");
            }
            assert!(text.contains("é"));
        }
    }

    #[test]
    fn code_wraps_on_graphemes_and_input_cannot_set_terminal_style() {
        let text = render("~~~txt\n  **raw**\n\n中文é👩‍💻\n~~~", 8, false, false);
        assert_eq!(text, "    **ra\n  w**\n  \n  中文é\n  👩‍💻");
        let unsafe_text = "Hello\x1b[2J\r\n&#27;[31mworld\x07\u{9b}0m";
        let safe = render(unsafe_text, 40, true, false);
        assert!(safe.contains("Hello") && safe.contains("world"));
        assert!(!safe.chars().any(|ch| ch.is_control() && ch != '\n'));
    }
}
