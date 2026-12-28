//! Markdown presentation only. Session content is never rewritten.
use crate::{i18n::Language, mascot::Palette};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
};

#[derive(Clone, Copy)]
pub(crate) struct MarkdownStyle {
    pub base: Style,
    pub palette: Palette,
}

#[cfg(test)]
fn render(language: Language, input: &str, width: u16, style: Style) -> Vec<Line<'static>> {
    render_blocks(
        language,
        input,
        width,
        MarkdownStyle {
            base: style,
            palette: Palette::Rgb,
        },
        |_| {},
    )
}

pub(crate) fn render_blocks(
    language: Language,
    input: &str,
    width: u16,
    style: MarkdownStyle,
    mut block: impl FnMut(std::ops::Range<usize>),
) -> Vec<Line<'static>> {
    let mut events = Parser::new_ext(
        input,
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH,
    );
    let mut writer = Writer::new(language, style, usize::from(width));
    let mut math_start = None;
    while let Some(event) = events.next() {
        if let Event::Start(Tag::Table(alignments)) = event {
            let rows = read_table(&mut events);
            let indent: usize = writer
                .prefixes
                .iter()
                .map(|p| Line::from(p.as_str()).width())
                .sum();
            writer.blank();
            let start = math_start.take().unwrap_or(writer.lines.len());
            for line in table_lines(
                language,
                rows,
                &alignments,
                usize::from(width).saturating_sub(indent),
                style,
            ) {
                writer.begin_line();
                writer.current.spans.extend(line.spans);
                writer.newline();
            }
            writer.blank();
            block(start..writer.lines.len());
        } else {
            // Inline math can expand into several rows, splitting its surrounding text.
            // Anchor the full source line, including any fallback diagnostic.
            if matches!(event, Event::InlineMath(_) | Event::DisplayMath(_)) {
                math_start.get_or_insert(writer.lines.len());
            }
            let line_end = matches!(
                event,
                Event::SoftBreak
                    | Event::HardBreak
                    | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item)
            );
            writer.event(event);
            if line_end {
                if let Some(start) = math_start.take() {
                    block(start..writer.lines.len());
                }
            }
        }
    }
    writer.finish()
}

struct Writer {
    language: Language,
    palette: Palette,
    lines: Vec<Line<'static>>,
    current: Line<'static>,
    styles: Vec<Style>,
    prefixes: Vec<String>,
    lists: Vec<Option<u64>>,
    links: Vec<String>,
    width: usize,
}

impl Writer {
    fn new(language: Language, style: MarkdownStyle, width: usize) -> Self {
        Self {
            language,
            palette: style.palette,
            lines: vec![],
            current: Line::default(),
            styles: vec![style.base],
            prefixes: vec![],
            lists: vec![],
            links: vec![],
            width,
        }
    }

    fn style(&self) -> Style {
        *self.styles.last().unwrap()
    }

    fn push_style(&mut self, style: Style) {
        self.styles.push(self.style().patch(style));
    }

    fn begin_line(&mut self) {
        if self.current.spans.is_empty() && !self.prefixes.is_empty() {
            self.current.spans.push(Span::styled(
                self.prefixes.concat(),
                self.palette.secondary(),
            ));
        }
    }

    fn text(&mut self, text: &str) {
        // Split before constructing a Line: Line::from removes newlines.
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.newline();
            }
            if !part.is_empty() {
                self.begin_line();
                let span = Span::styled(part.replace('\t', "    "), self.style());
                if self.current.spans.is_empty() {
                    self.current.spans = vec![span];
                } else {
                    self.current.spans.push(span);
                }
            }
        }
    }

    fn secondary(&mut self, text: &str) {
        self.push_style(
            Style::default()
                .fg(self.palette.secondary())
                .remove_modifier(Modifier::UNDERLINED | Modifier::BOLD | Modifier::ITALIC),
        );
        self.text(text);
        self.styles.pop();
    }

    fn newline(&mut self) {
        self.lines.push(std::mem::take(&mut self.current));
    }

    fn flush(&mut self) {
        if !self.current.spans.is_empty() {
            self.newline();
        }
    }

    fn blank(&mut self) {
        self.flush();
        if self.lines.last().is_some_and(|line| line.width() > 0) {
            self.lines.push(Line::default());
        }
    }

    fn math(&mut self, source: &str, display: bool) {
        let indent = Line::from(self.prefixes.concat()).width();
        let available = self.width.saturating_sub(indent);
        if display {
            self.blank();
        }
        match crate::math::render(self.language, source, available, display) {
            Ok(lines) => {
                if !display && lines.len() == 1 {
                    self.text(&lines[0]);
                } else {
                    self.flush();
                    for line in lines {
                        self.text(&line);
                        self.newline();
                    }
                }
            }
            Err(error) => {
                let delimiter = if display { "$$" } else { "$" };
                self.text(&format!("{delimiter}{source}{delimiter}"));
                self.newline();
                self.push_style(Style::default().fg(Color::Yellow));
                self.text(&format!(
                    "⚠ LaTeX: {}",
                    error.lines().next().unwrap_or(&error)
                ));
                self.styles.pop();
                self.newline();
            }
        }
        if display {
            self.blank();
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    self.blank();
                    let weight = match level {
                        HeadingLevel::H1 => Modifier::BOLD | Modifier::UNDERLINED,
                        HeadingLevel::H2 => Modifier::BOLD,
                        HeadingLevel::H3 => Modifier::BOLD | Modifier::ITALIC,
                        _ => Modifier::ITALIC,
                    };
                    self.push_style(Style::default().add_modifier(weight));
                }
                Tag::Strong => self.push_style(Style::default().add_modifier(Modifier::BOLD)),
                Tag::Emphasis => self.push_style(Style::default().add_modifier(Modifier::ITALIC)),
                Tag::Strikethrough => {
                    self.push_style(Style::default().add_modifier(Modifier::CROSSED_OUT))
                }
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.prefixes.push("│ ".into());
                }
                Tag::CodeBlock(kind) => {
                    self.blank();
                    if let CodeBlockKind::Fenced(language) = kind {
                        if !language.is_empty() {
                            self.secondary(&format!("  {language}"));
                            self.newline();
                        }
                    }
                    self.prefixes.push("  ".into());
                    self.push_style(Style::default());
                }
                Tag::List(start) => {
                    self.flush();
                    self.lists.push(start);
                }
                Tag::Item => {
                    self.flush();
                    let marker = match self.lists.last_mut() {
                        Some(Some(number)) => {
                            let marker = format!("{number}. ");
                            *number += 1;
                            marker
                        }
                        _ => "• ".into(),
                    };
                    self.secondary(&marker);
                    self.prefixes.push(" ".repeat(Line::from(marker).width()));
                }
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    self.links.push(dest_url.to_string());
                    self.push_style(
                        Style::default()
                            .fg(self.palette.accent())
                            .add_modifier(Modifier::UNDERLINED),
                    );
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    self.styles.pop();
                    self.blank();
                }
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                    self.styles.pop();
                }
                TagEnd::Paragraph => {
                    if self.lists.is_empty() {
                        self.blank();
                    } else {
                        self.flush();
                    }
                }
                TagEnd::BlockQuote(_) => {
                    self.flush();
                    self.prefixes.pop();
                    self.blank();
                }
                TagEnd::CodeBlock => {
                    self.flush();
                    self.prefixes.pop();
                    self.styles.pop();
                    self.blank();
                }
                TagEnd::Item => {
                    self.flush();
                    self.prefixes.pop();
                }
                TagEnd::List(_) => {
                    self.lists.pop();
                    if self.lists.is_empty() {
                        self.blank();
                    }
                }
                TagEnd::Link | TagEnd::Image => {
                    self.styles.pop();
                    if let Some(url) = self.links.pop() {
                        if !self.current.to_string().ends_with(&url) {
                            self.secondary(&format!(" ({url})"));
                        }
                    }
                }
                _ => {}
            },
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::Code(text) => {
                let code = if !self.links.is_empty() {
                    Style::default()
                } else if self.palette == Palette::Mono {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.palette.color([155, 199, 157]))
                };
                self.push_style(code);
                self.text(&text);
                self.styles.pop();
            }
            Event::SoftBreak | Event::HardBreak => self.newline(),
            Event::Rule => {
                self.blank();
                self.push_style(Style::default().fg(Color::DarkGray));
                self.text("────────");
                self.styles.pop();
                self.blank();
            }
            Event::TaskListMarker(checked) => self.text(if checked { "[x] " } else { "[ ] " }),
            Event::FootnoteReference(text) => self.text(&format!("[{text}]")),
            Event::InlineMath(text) => self.math(&text, false),
            Event::DisplayMath(text) => self.math(&text, true),
        }
    }

    fn finish(mut self) -> Vec<Line<'static>> {
        self.flush();
        while self.lines.last().is_some_and(|line| line.spans.is_empty()) {
            self.lines.pop();
        }
        self.lines
    }
}

type Row<'a> = Vec<Vec<Event<'a>>>;

fn read_table<'a>(events: &mut impl Iterator<Item = Event<'a>>) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = Vec::new();
    for event in events {
        match event {
            Event::End(TagEnd::Table) => break,
            Event::Start(Tag::TableCell) => cell.clear(),
            Event::End(TagEnd::TableCell) => row.push(std::mem::take(&mut cell)),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
            Event::Start(Tag::TableHead | Tag::TableRow) => {}
            other => cell.push(other),
        }
    }
    rows
}

fn render_cell(
    language: Language,
    events: &[Event<'_>],
    width: usize,
    style: MarkdownStyle,
) -> Vec<Line<'static>> {
    let mut writer = Writer::new(language, style, width);
    for event in events {
        writer.event(event.clone());
    }
    writer.finish()
}

fn wrap_cell(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let mut wrapped = Vec::new();
    for line in lines {
        let mut row = Line::default();
        let mut used = 0;
        for grapheme in line.styled_graphemes(Style::default()) {
            let cells = Span::raw(grapheme.symbol).width();
            if used + cells > width && used > 0 {
                wrapped.push(std::mem::take(&mut row));
                used = 0;
            }
            row.spans
                .push(Span::styled(grapheme.symbol.to_string(), grapheme.style));
            used += cells;
        }
        wrapped.push(row);
    }
    wrapped
}

fn table_lines(
    language: Language,
    rows: Vec<Row<'_>>,
    alignments: &[Alignment],
    width: usize,
    style: MarkdownStyle,
) -> Vec<Line<'static>> {
    let columns = alignments.len();
    if columns == 0 {
        return vec![];
    }
    // Very narrow terminals read each row vertically instead of cutting off columns.
    if width < columns * 5 + 1 {
        let headers: Vec<_> = rows
            .first()
            .into_iter()
            .flatten()
            .map(|cell| Text::from(render_cell(language, cell, width, style)).to_string())
            .collect();
        let mut lines = Vec::new();
        if rows.len() == 1 {
            return headers.into_iter().map(Line::from).collect();
        }
        for row in rows.into_iter().skip(1) {
            for (index, cell) in row.into_iter().enumerate() {
                lines.push(Line::from(Span::styled(
                    format!("{}:", headers[index]),
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                lines.extend(render_cell(language, &cell, width, style));
            }
            lines.push(Line::default());
        }
        return lines;
    }
    let mut widths = vec![2; columns];
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(
                render_cell(language, cell, width, style)
                    .iter()
                    .map(Line::width)
                    .max()
                    .unwrap_or(0),
            );
        }
    }
    let available = width - columns * 3 - 1;
    while widths.iter().sum::<usize>() > available {
        let index = (0..columns).max_by_key(|&index| widths[index]).unwrap();
        widths[index] -= 1;
    }
    let border = Style::default().fg(Color::DarkGray);
    let edge = |left, middle: &str, right| {
        Line::from(Span::styled(
            format!(
                "{left}{}{right}",
                widths
                    .iter()
                    .map(|width| "─".repeat(width + 2))
                    .collect::<Vec<_>>()
                    .join(middle)
            ),
            border,
        ))
    };
    let mut output = vec![edge("┌", "┬", "┐")];
    let row_count = rows.len();
    for (row_index, row) in rows.into_iter().enumerate() {
        let cells: Vec<_> = row
            .into_iter()
            .zip(&widths)
            .map(|(cell, &width)| wrap_cell(render_cell(language, &cell, width, style), width))
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_index in 0..height {
            let mut spans = vec![Span::styled("│ ", border)];
            for (index, cell) in cells.iter().enumerate() {
                let line = cell.get(line_index).cloned().unwrap_or_default();
                let padding = widths[index].saturating_sub(line.width());
                let left = match alignments[index] {
                    Alignment::Right => padding,
                    Alignment::Center => padding / 2,
                    _ => 0,
                };
                spans.push(Span::raw(" ".repeat(left)));
                spans.extend(line.spans.into_iter().map(|span| {
                    if row_index == 0 {
                        span.patch_style(Style::default().add_modifier(Modifier::BOLD))
                    } else {
                        span
                    }
                }));
                spans.push(Span::raw(" ".repeat(padding - left)));
                spans.push(Span::styled(
                    if index + 1 == columns {
                        " │"
                    } else {
                        " │ "
                    },
                    border,
                ));
            }
            output.push(Line::from(spans));
        }
        if row_index == 0 && row_count > 1 {
            output.push(edge("├", "┼", "┤"));
        }
    }
    output.push(edge("└", "┴", "┘"));
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_inline_fractions_keep_the_sentence_and_group_compound_terms() {
        for width in [32, 120] {
            for (source, expected) in [
                (
                    r"平均每行数据量为 $\frac{s}{n}$。",
                    "平均每行数据量为 s/n。",
                ),
                (r"Mean $\frac{a+b}{2}$.", "Mean (a + b)/2."),
                (r"比例 $p = \frac{1}{2a}$。", "比例 p = 1/(2a)。"),
                (r"取 $\frac{\alpha}{12}$。", "取 α/12。"),
                (r"$\frac{1}{x}+\frac{1}{y}$", "1/x + 1/y"),
            ] {
                let lines = render(Language::ZhCn, source, width, Style::default());
                assert_eq!(
                    Text::from(lines).to_string(),
                    expected,
                    "{source} at {width}"
                );
            }
        }
        let table = "| Name | Ratio |\n|---|---|\n| Mean | $\\frac{s}{n}$ |";
        let lines = render(Language::EnUs, table, 32, Style::default());
        assert!(lines.iter().any(|row| {
            let text = row.to_string();
            text.contains("Mean") && text.contains("s/n")
        }));
    }

    #[test]
    fn display_and_structured_fractions_retain_their_vertical_layout() {
        for source in [
            r"$$\frac{s}{n}$$",
            r"$\dfrac{s}{n}$",
            r"$\frac{\frac{1}{x}}{y}$",
            r"$\frac{x}{y}^2$",
            r"$2\frac{1}{3}$",
            r"$\frac{1}{2}x$",
        ] {
            let lines = render(Language::EnUs, source, 80, Style::default());
            let text = Text::from(lines).to_string();
            assert!(
                text.contains('─') && !text.contains('⚠'),
                "{source}: {text}"
            );
        }
        let lines = render(Language::EnUs, r"$\frac{s}{n}$", 2, Style::default());
        assert_eq!(Text::from(lines).to_string(), "s\n─\nn");
    }

    #[test]
    fn formulas_render_symbols_fractions_and_scripts_without_changing_code() {
        let source = r"公式 $E = mc^2$；$a_{ij}^{(k)}$。

$$\iiint_{\Omega} \nabla \cdot \mathbf{F}\;\mathrm{d}V = \oiint_{\partial\Omega} \mathbf{F}\cdot\mathbf{n}\;\mathrm{d}S$$

$$\nabla \cdot \mathbf{F} = \frac{\partial P}{\partial x} + \frac{\partial Q}{\partial y} + \frac{\partial R}{\partial z}$$

`$E = mc^2$`

```latex
\frac{x}{y}
```";
        let text = Text::from(render(Language::ZhCn, source, 140, Style::default())).to_string();
        assert!(text.contains("公式 E = mc²；aᵢⱼ⁽ᵏ⁾。"), "{text}");
        assert!(
            text.contains('∭') && text.contains('∯') && text.contains("∂Ω"),
            "{text}"
        );
        assert!(text.contains('𝐅') && text.contains('𝐧'), "{text}");
        assert!(
            text.contains("∂P") && text.contains("∂x") && text.contains("──"),
            "{text}"
        );
        assert!(!text.contains("\\iiint") && !text.contains("⚠"), "{text}");
        assert!(
            text.contains("$E = mc^2$") && text.contains(r"\frac{x}{y}"),
            "{text}"
        );
    }

    #[test]
    fn formula_errors_keep_the_exact_source_and_table_math_stays_inside_its_cell() {
        let text = Text::from(render(
            Language::ZhCn,
            r"$$\unknown{X}\;Y$$",
            80,
            Style::default(),
        ))
        .to_string();
        assert!(
            text.contains(r"$$\unknown{X}\;Y$$") && text.contains("⚠ LaTeX:"),
            "{text}"
        );
        let incomplete = Text::from(render(
            Language::ZhCn,
            r"正在生成 $\frac{x}",
            80,
            Style::default(),
        ))
        .to_string();
        assert!(
            incomplete.contains(r"$\frac{x}") && !incomplete.contains("⚠"),
            "{incomplete}"
        );
        let lines = render(Language::ZhCn, "| 说明 | 公式 |\n| --- | ---: |\n| 分式 | $\\frac{x}{y}$ |\n| 上下标 | $a_{ij}^{(k)}$ |", 40, Style::default());
        assert!(lines.iter().all(|line| line.width() == lines[0].width()));
        let text = Text::from(lines).to_string();
        assert!(
            text.contains("aᵢⱼ⁽ᵏ⁾") && !text.contains("\\frac"),
            "{text}"
        );
    }

    #[test]
    fn tui_tone_uses_weight_for_prose_and_only_underlines_the_link_label() {
        let lines = render(Language::ZhCn, "# 标题\n### 小节\n**结论** [**阅读**](artifact://result)\n\n|状态|命令|\n|---|---|\n|成功|`cmd`|", 80, Style::default());
        let style = |label: &str| {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .find(|span| span.content == label)
                .unwrap()
                .style
        };
        assert!(style("结论").add_modifier.contains(Modifier::BOLD));
        assert_eq!(style("结论").fg, None);
        assert!(style("标题")
            .add_modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED));
        assert!(style("小节")
            .add_modifier
            .contains(Modifier::BOLD | Modifier::ITALIC));
        assert!(style("阅读")
            .add_modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED));
        let url = style(" (artifact://result)");
        assert_ne!(style("阅读").fg, url.fg);
        assert!(!url
            .add_modifier
            .intersects(Modifier::UNDERLINED | Modifier::BOLD));
        // Table wrapping splits a cell into graphemes.
        assert!(lines.iter().any(|line| line.to_string().contains("cmd")));
        for glyph in ["c", "m", "d"] {
            assert_eq!(style(glyph).fg, Some(Color::Rgb(155, 199, 157)));
            assert!(!style(glyph).add_modifier.contains(Modifier::BOLD));
        }
    }

    #[test]
    fn tui_tone_respects_palette_and_keeps_code_links_identifiable() {
        for palette in [Palette::Rgb, Palette::Indexed, Palette::Mono] {
            let style = MarkdownStyle {
                base: Style::default(),
                palette,
            };
            let lines = render_blocks(
                Language::EnUs,
                "[`file`](path) and `code`",
                80,
                style,
                |_| {},
            );
            let line = &lines[0];
            assert_eq!(line.to_string(), "file (path) and code");
            let file = line.spans[0].style;
            assert!(file.add_modifier.contains(Modifier::UNDERLINED));
            assert_eq!(file.fg, Some(palette.accent()));
            let code = line.spans.last().unwrap().style;
            if palette == Palette::Mono {
                assert!(code.add_modifier.contains(Modifier::BOLD));
                assert!(line
                    .spans
                    .iter()
                    .all(|s| matches!(s.style.fg, None | Some(Color::Reset))));
            } else {
                assert_eq!(code.fg, Some(palette.color([155, 199, 157])));
            }
        }
    }

    #[test]
    fn markdown_keeps_block_structure_and_inline_content() {
        let lines = render(Language::ZhCn, "## 能力\n\n第一段\n第二行\n\n- **检查**项目\n- 查看 `src/main.rs`\n\n[来源](https://example.com)\n\n```rust\nfn main() {\n    println!(\"ok\");\n}\n```", 80, Style::default());
        let text = Text::from(lines.clone()).to_string();
        assert!(
            text.contains("能力\n\n第一段\n第二行\n\n• 检查项目\n• 查看 src/main.rs"),
            "{text}"
        );
        assert!(text.contains("来源 (https://example.com)"));
        assert!(
            text.contains("  fn main() {\n      println!(\"ok\");\n  }"),
            "{text}"
        );
        assert!(!text.contains("**"));
        assert!(!text.contains("```"));
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.content == "检查"
                    && span.style.add_modifier.contains(Modifier::BOLD))
        );
    }

    #[test]
    fn table_wraps_chinese_and_preserves_all_cells_in_a_narrow_view() {
        let markdown = "| 名称 | 描述 |\n| --- | --- |\n| Achbit | 中文开发环境 é |\n| Pi | 终端 |";
        for width in [24, 60] {
            let lines = render(Language::ZhCn, markdown, width, Style::default());
            assert!(
                lines.iter().all(|line| line.width() <= usize::from(width)),
                "{lines:?}"
            );
            assert!(lines.first().unwrap().to_string().starts_with('┌'));
            assert!(lines.last().unwrap().to_string().ends_with('┘'));
            assert!(lines.iter().all(|line| line.width() == lines[0].width()));
            let visible: String = Text::from(lines)
                .to_string()
                .chars()
                .filter(|c| !c.is_whitespace() && !"│├┼┤─┌┬┐└┴┘".contains(*c))
                .collect();
            assert!(visible.contains("Achbit"), "{visible}");
            assert!(visible.contains("中文开发环境é"), "{visible}");
            assert!(visible.contains("Pi终端"), "{visible}");
        }
        let narrow = Text::from(render(Language::ZhCn, markdown, 8, Style::default())).to_string();
        assert!(narrow.contains("名称:\nAchbit"));
        assert!(narrow.contains("描述:\n中文开发环境 é"));
        let header_only = Text::from(render(
            Language::ZhCn,
            "| 名称 | 描述 |\n| --- | --- |",
            8,
            Style::default(),
        ))
        .to_string();
        assert!(header_only.contains("名称\n描述"));
    }

    #[test]
    fn incomplete_stream_keeps_code_and_nested_list_lines() {
        let text = Text::from(render(
            Language::ZhCn,
            "1. 第一项\n   - 子项\n2. 第二项\n\n```text\n还在生成\nnext",
            40,
            Style::default(),
        ))
        .to_string();
        assert!(text.contains("1. 第一项\n   • 子项\n2. 第二项"), "{text}");
        assert!(text.contains("  还在生成\n  next"), "{text}");
    }
}
