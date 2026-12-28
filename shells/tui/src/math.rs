//! Character-cell math presentation. Parsing errors retain their original source in Markdown.
use crate::i18n::Language;
use pulldown_latex::{
    event::{Content, Dimension, DimensionUnit, Grouping, ScriptPosition, ScriptType, Visual},
    Event, Parser, RenderConfig, Storage,
};
use ratatui::{style::Style, text::Line};
use unicode_width::UnicodeWidthChar;

pub(crate) fn render(
    language: Language,
    source: &str,
    width: usize,
    display: bool,
) -> Result<Vec<String>, String> {
    let storage = Storage::new();
    // Validate before rendering: an unknown command must not become a successful equation.
    let events = Parser::new(source, &storage)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    if !display && events.contains(&Event::Visual(Visual::Fraction(None))) {
        if let Some(line) = compact_fractions(&events).and_then(|row| render_cells(row).ok()) {
            if !line.contains('\n') && Line::from(line.as_str()).width() <= width {
                return Ok(vec![line]);
            }
        }
    }
    let rendered = render_cells(cell_events(events, width))?;
    fit(language, &rendered, width.max(1))
}

fn render_cells(events: Vec<Event<'_>>) -> Result<String, String> {
    let mut mathml = String::new();
    pulldown_latex::push_mathml(
        &mut mathml,
        events.into_iter().map(Ok::<_, std::convert::Infallible>),
        RenderConfig::default(),
    )
    .map_err(|error| error.to_string())?;
    tui_math::MathRenderer::new()
        .render_mathml(&mathml)
        .map_err(|error| error.to_string())
}

fn variable_or_number(event: &Event<'_>) -> bool {
    match event {
        Event::Content(Content::Ordinary { content, .. }) => content.is_alphabetic(),
        Event::Content(Content::Number(number)) => !number.contains(','),
        _ => false,
    }
}

fn additive(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Content(Content::BinaryOp {
            content: '+' | '−' | '±',
            ..
        })
    )
}

fn fraction_part<'a, 'src>(
    input: &mut std::slice::Iter<'a, Event<'src>>,
) -> Option<&'a [Event<'src>]> {
    let part = match input.next()? {
        Event::Begin(Grouping::Normal) => {
            let rest = input.as_slice();
            let end = input.position(|e| matches!(e, Event::End))?;
            &rest[..end]
        }
        atom => std::slice::from_ref(atom),
    };
    // Only flat terms are eligible. An inner group or script requires the full renderer.
    (variable_or_number(part.first()?)
        && variable_or_number(part.last()?)
        && part.iter().all(|e| variable_or_number(e) || additive(e)))
    .then_some(part)
}

// Only flatten a complete, unambiguous row. A mixed number, adjacent factor,
// script or style override needs the original fraction's layout and scope.
fn compact_fractions<'a>(events: &[Event<'a>]) -> Option<Vec<Event<'a>>> {
    let boundary =
        |e: &Event<'_>| additive(e) || matches!(e, Event::Content(Content::Relation { .. }));
    let symbol = |content| {
        Event::Content(Content::Ordinary {
            content,
            stretchy: false,
        })
    };
    let mut row = Vec::with_capacity(events.len());
    let mut input = events.iter();
    while let Some(event) = input.next() {
        if variable_or_number(event) || boundary(event) {
            row.push(event.clone());
            continue;
        }
        if !matches!(event, Event::Visual(Visual::Fraction(None)))
            || !row.last().is_none_or(boundary)
        {
            return None;
        }
        let numerator = fraction_part(&mut input)?;
        let denominator = fraction_part(&mut input)?;
        let append = |row: &mut Vec<Event<'a>>, part: &[Event<'a>], grouped: bool| {
            if grouped {
                row.push(symbol('('));
            }
            row.extend_from_slice(part);
            if grouped {
                row.push(symbol(')'));
            }
        };
        append(&mut row, numerator, numerator.iter().any(additive));
        row.push(symbol('/'));
        append(&mut row, denominator, denominator.len() > 1);
        if !input.as_slice().first().is_none_or(boundary) {
            return None;
        }
    }
    Some(row)
}

// Only adjust single-cell atoms, never text, compound expressions or literal LaTeX.
fn atom_len(events: &[Event<'_>]) -> Option<usize> {
    let (atom, len) = match events {
        [Event::Begin(Grouping::Normal), Event::Content(atom), Event::End, ..] => (atom, 3),
        [Event::Content(atom), ..] => (atom, 1),
        _ => return None,
    };
    match atom {
        Content::Ordinary { content, .. } if content.width() == Some(1) => Some(len),
        Content::Number(n) if n.len() == 1 => Some(len),
        _ => None,
    }
}

fn cell_events(events: Vec<Event<'_>>, width: usize) -> Vec<Event<'_>> {
    let mut output = Vec::with_capacity(events.len());
    let mut input = events.into_iter();
    while let Some(event) = input.next() {
        let Some(len) = atom_len(input.as_slice()) else {
            output.push(event);
            continue;
        };
        let after = &input.as_slice()[len..];
        match event {
            Event::Script {
                ty: ScriptType::Superscript,
                position: ScriptPosition::AboveBelow,
            } if matches!(
                after.first(),
                Some(Event::Content(Content::Ordinary { content: '‾', .. }))
            ) =>
            {
                // pulldown-latex uses an overline. tui-math combines the macron with its base.
                output.push(event);
                output.extend(input.by_ref().take(len));
                input.next();
                output.push(Event::Content(Content::Ordinary {
                    content: '¯',
                    stretchy: false,
                }));
            }
            Event::Visual(Visual::Fraction(None)) if width >= 3 && atom_len(after).is_some() => {
                // A one-cell rule looks like a minus. Center both terms on a three-cell rule.
                let pad = Event::Space {
                    width: Some(Dimension::new(1., DimensionUnit::Em)),
                    height: None,
                };
                output.extend([event, Event::Begin(Grouping::Normal), pad.clone()]);
                output.extend(input.by_ref().take(len));
                output.extend([pad, Event::End]);
            }
            _ => output.push(event),
        }
    }
    output
}

fn break_column(grid: &[Vec<String>], col: usize) -> bool {
    if !grid.iter().all(|row| row[col] == " ") {
        return false;
    }
    // A blank inside a limit (e.g. i = 1) is not a gap between math elements.
    grid.windows(3).all(|rows| {
        if col + 1 >= rows[1].len() {
            return true;
        }
        let operator = |cell: &str| matches!(cell, "∑" | "∏" | "∫" | "∬" | "∭" | "∮" | "⋃" | "⋂");
        !(operator(&rows[1][col - 1]) || operator(&rows[1][col + 1]))
            || [&rows[0], &rows[2]]
                .iter()
                .all(|row| row[col - 1] == " " || row[col + 1] == " ")
    })
}

// Wrap the whole two-dimensional grid at empty columns. Wrapping each text row
// independently would detach denominators and limits from their numerators/operators.
fn fit(language: Language, rendered: &str, width: usize) -> Result<Vec<String>, String> {
    let mut grid: Vec<Vec<String>> = rendered
        .lines()
        .map(|text| {
            let line = Line::from(text);
            let mut cells = Vec::new();
            for grapheme in line.styled_graphemes(Style::default()) {
                let size = Line::from(grapheme.symbol).width();
                if size == 0 {
                    if let Some(last) = cells.last_mut() {
                        *last += grapheme.symbol;
                    }
                } else {
                    cells.push(grapheme.symbol.to_string());
                    cells.extend(std::iter::repeat_n(String::new(), size - 1));
                }
            }
            cells
        })
        .collect();
    let mut remaining = grid.iter().map(Vec::len).max().unwrap_or(0);
    for row in &mut grid {
        row.resize(remaining, " ".into());
    }
    let mut result = Vec::new();
    while remaining > 0 {
        let count = if remaining <= width {
            remaining
        } else {
            (1..=width)
                .rev()
                .find(|&col| break_column(&grid, col))
                .ok_or_else(|| language.format("tui.formula.width", &[width.to_string()]))?
        };
        if !result.is_empty() {
            result.push(String::new());
        }
        result.extend(
            grid.iter()
                .map(|row| row[..count].concat().trim_end().to_string()),
        );
        for row in &mut grid {
            row.drain(..count);
        }
        remaining -= count;
        while remaining > 0 && grid.iter().all(|row| row[0] == " ") {
            for row in &mut grid {
                row.remove(0);
            }
            remaining -= 1;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(language: Language, source: &str, width: usize) -> Result<Vec<String>, String> {
        render(language, source, width, true)
    }

    #[test]
    fn mean_keeps_the_accent_fraction_and_sum_limits_aligned() {
        let mean = r"\bar{x} = \frac{1}{n}\sum_{i=1}^{n}x_i";
        for width in (5..=23).chain([116]) {
            let lines = display(Language::EnUs, mean, width).unwrap();
            assert!(lines
                .iter()
                .all(|s| Line::from(s.as_str()).width() <= width));
            let text = lines.join("\n");
            assert!(text.contains("x̄ =") && text.contains("xᵢ"), "{text}");
            for (symbol, top, bottom) in [("───", "1", "n"), ("∑", "n", "i = 1")] {
                let (row, line) = lines
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.contains(symbol))
                    .unwrap();
                let center = |s: &str, token: &str| {
                    let (before, _) = s
                        .split_once(token)
                        .unwrap_or_else(|| panic!("{token} in {text}"));
                    Line::from(before).width() + Line::from(token).width() / 2
                };
                let col = center(line, symbol);
                assert_eq!(center(&lines[row - 1], top), col, "{text}");
                assert_eq!(center(&lines[row + 1], bottom), col, "{text}");
            }
        }
    }

    #[test]
    fn narrow_formulas_wrap_as_aligned_blocks() {
        let lines = display(
            Language::EnUs,
            r"\frac{AB}{xy} + \frac{CD}{zw} = \frac{EF}{uv}",
            12,
        )
        .unwrap();
        assert!(lines
            .iter()
            .all(|line| Line::from(line.as_str()).width() <= 12));
        for (numerator, denominator) in [("AB", "xy"), ("CD", "zw"), ("EF", "uv")] {
            let row = lines
                .iter()
                .position(|line| line.contains(numerator))
                .unwrap();
            assert!(lines[row + 1].contains("──"));
            assert_eq!(lines[row].find(numerator), lines[row + 2].find(denominator));
        }
        assert!(display(Language::EnUs, r"\frac{abcdefghijklmnop}{qrstuvwxyzabcdef}", 8).is_err(),
            "an indivisible fraction must not turn into unrelated wrapped numerator/denominator rows");
        let fraction = r"\frac{abcdefghijklmnop}{qrstuvwxyzabcdef}";
        assert_eq!(
            display(Language::ZhCn, fraction, 8).unwrap_err(),
            "公式需要更宽的窗口（当前可用 8 列）"
        );
        assert_eq!(
            display(Language::EnUs, fraction, 8).unwrap_err(),
            "Formula needs a wider view (8 columns available)"
        );
    }
}
