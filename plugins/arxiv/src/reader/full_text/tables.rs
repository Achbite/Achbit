//! Keep the converter's inline Markdown (including math) for every cell.
//! The default table handler drops body row headings and extra header rows.
use htmd::Element;
use std::{collections::HashMap, rc::Rc, sync::Mutex};

struct Cell {
    text: String,
    rows: usize,
    cols: usize,
}

type Row = Vec<Cell>;

struct Collector {
    cells: HashMap<usize, Cell>,
    rows: HashMap<usize, Row>,
    expansion_left: usize,
}

fn span(element: &Element, name: &str) -> usize {
    element
        .attrs
        .iter()
        .find(|a| a.name.local.as_ref() == name)
        .and_then(|a| a.value.trim().parse().ok())
        .unwrap_or(1)
}

// htmd visits children before parents. DOM identities stay local to this
// conversion, so nested tables cannot mix their cells with the outer row.
pub(super) fn handler() -> impl Fn(Element) -> Option<String> {
    let tables = Mutex::new(Collector {
        cells: HashMap::new(),
        rows: HashMap::new(),
        expansion_left: 4 * 1024 * 1024,
    });
    move |e: Element| tables.lock().expect("table state").collect(e)
}

impl Collector {
    fn collect(&mut self, e: Element) -> Option<String> {
        let key = Rc::as_ptr(e.node) as usize;
        if e.tag == "tr" {
            // A row can be entirely occupied by preceding row spans.
            let row = e
                .node
                .children
                .borrow()
                .iter()
                .filter_map(|cell| self.cells.remove(&(Rc::as_ptr(cell) as usize)))
                .collect();
            self.rows.insert(key, row);
            return None;
        }
        if matches!(e.tag, "td" | "th") {
            let text = e.content.split_whitespace().collect::<Vec<_>>().join(" ");
            self.cells.insert(
                key,
                Cell {
                    text: text.replace('|', "\\|"),
                    rows: span(&e, "rowspan"),
                    cols: span(&e, "colspan").max(1),
                },
            );
            return None;
        }

        // The HTML parser supplies a tbody even for bare tr elements.
        let mut groups = Vec::new();
        for group in e.node.children.borrow().iter() {
            let rows: Vec<Row> = group
                .children
                .borrow()
                .iter()
                .filter_map(|row| self.rows.remove(&(Rc::as_ptr(row) as usize)))
                .collect();
            if !rows.is_empty() {
                groups.push(rows);
            }
        }

        let mut text = format!("\n\n{}\n\n", e.content.trim());
        if let Some(grid) = layout(&groups, &mut self.expansion_left) {
            let width = grid.iter().map(Vec::len).max().unwrap_or_default();
            for (index, row) in grid.into_iter().enumerate() {
                write_row(
                    &mut text,
                    (0..width).map(|i| row.get(i).copied().flatten().unwrap_or("")),
                );
                if index == 0 {
                    write_row(&mut text, std::iter::repeat_n("---", width));
                }
            }
        } else {
            text.push_str("[Table in source order, spans not expanded]\n");
            for row in groups.iter().flatten() {
                write_row(&mut text, row.iter().map(|cell| cell.text.as_str()));
            }
        }
        text.push('\n');
        Some(text)
    }
}

fn write_row<'a>(out: &mut String, cells: impl Iterator<Item = &'a str>) {
    out.push('|');
    for value in cells {
        out.push(' ');
        out.push_str(value);
        out.push_str(" |");
    }
    out.push('\n');
}

/// Index only a numbered caption adjacent to a rendered grid. Ordinary
/// references to tables elsewhere in the paper are not destinations.
pub(super) fn caption_numbers(text: &str, limit: usize) -> Vec<u32> {
    fn caption(line: &str) -> Option<u32> {
        let (label, _) = line.strip_prefix("Table ")?.split_once(':')?;
        if !label.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        label.parse::<u32>().ok().filter(|n| *n > 0)
    }
    let row = |line: &str| line.starts_with("| ") && line.ends_with(" |");
    let divider = |line: &&str| {
        line.starts_with("| --- |") && line.trim_matches('|').split('|').all(|s| s == " --- ")
    };
    let mut numbers = Vec::new();
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .peekable();
    let mut before = None;
    while let Some(line) = lines.next() {
        if line.starts_with("```") {
            lines.find(|line| line.starts_with("```"));
            before = None;
            continue;
        }
        if !row(line) || lines.next_if(divider).is_none() {
            before = caption(line);
            continue;
        }
        while lines.next_if(|s| row(s)).is_some() {}
        // If this grid already has a caption, leave any following one
        // available for the next grid.
        let number = before.take().or_else(|| {
            let n = caption(lines.peek()?)?;
            lines.next();
            Some(n)
        });
        if let Some(number) = number {
            if !numbers.contains(&number) {
                numbers.push(number);
                if numbers.len() == limit {
                    break;
                }
            }
        }
    }
    numbers
}

// Bound both the logical grid and the amount of repeated text generated
// across the whole article. Keep the physical rows if a span is ambiguous.
fn layout<'a>(groups: &'a [Vec<Row>], budget: &mut usize) -> Option<Vec<Vec<Option<&'a str>>>> {
    const MAX_CELLS: usize = 65_536;
    let height: usize = groups.iter().map(Vec::len).sum();
    if height > MAX_CELLS {
        return None;
    }
    let mut grid: Vec<Vec<Option<&str>>> = vec![Vec::new(); height];
    let mut base = 0;
    let mut width = 0;
    // Charge attempted work as well, even if a later cell forces a fallback.
    for group in groups {
        for (index, row) in group.iter().enumerate() {
            let y = base + index;
            let mut x = 0;
            for cell in row {
                while grid[y].get(x).is_some_and(Option::is_some) {
                    x += 1;
                }
                let end = x.checked_add(cell.cols)?;
                if end.checked_mul(height)? > MAX_CELLS {
                    return None;
                }
                if end > width {
                    *budget = budget.checked_sub((end - width) * (height + 1) * 6)?;
                    width = end;
                }
                let remaining = group.len() - index;
                let rows = if cell.rows == 0 {
                    remaining
                } else {
                    cell.rows.min(remaining)
                };
                *budget =
                    budget.checked_sub((cell.cols * rows - 1).checked_mul(cell.text.len())?)?;
                for line in &mut grid[y..y + rows] {
                    if line.len() < end {
                        line.resize(end, None);
                    }
                    for slot in &mut line[x..end] {
                        if slot.replace(&cell.text).is_some() {
                            return None;
                        }
                    }
                }
                x = end;
            }
        }
        base += group.len();
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::super::html_blocks;

    fn convert(table: &str) -> String {
        let html = format!("<article class='ltx_document'><table>{table}</table></article>");
        html_blocks(&html).unwrap().unwrap().remove(0).text
    }

    #[test]
    fn keeps_row_names_group_headings_and_all_data_columns() {
        let text = convert(
            "<caption>Routing</caption><thead>
             <tr><th></th><th colspan='3'>First choice</th><th colspan='3'>First or second choice</th></tr>
             <tr><th></th><th>Layer 0</th><th>Layer 15</th><th>Layer 31</th>
             <th>Layer 0</th><th>Layer 15</th><th>Layer 31</th></tr></thead>
             <tbody><tr><th>Github</th><td>14.9%</td><td>28.1%</td><td>19.7%</td>
             <td>49.9%</td><td>66.9%</td><td>49.2%</td></tr></tbody>",
        );
        assert!(text.contains("Routing"), "{text}");
        assert!(text.contains("|  | First choice | First choice | First choice | First or second choice | First or second choice | First or second choice |"), "{text}");
        assert!(
            text.contains("|  | Layer 0 | Layer 15 | Layer 31 | Layer 0 | Layer 15 | Layer 31 |"),
            "{text}"
        );
        assert!(
            text.contains("| Github | 14.9% | 28.1% | 19.7% | 49.9% | 66.9% | 49.2% |"),
            "{text}"
        );
    }

    #[test]
    fn expands_row_spans_within_each_group_and_keeps_math() {
        let text = convert(
            "<tbody><tr><th></th><td rowspan='2'>Active Params</td><td>German</td></tr>
             <tr><th>Model</th><td>MMLU</td></tr>
             <tr><th>LLaMA 2 70B</th><td>70B</td><td>64.2%</td></tr>
             <tr><th>Mixtral 8x7B</th><td>13B</td><td>71.5%</td></tr></tbody>
             <tbody><tr><th rowspan='0'>Test</th><td colspan='2'>A</td></tr>
             <tr><td>B</td><td><math alttext='x+y'>wrong</math></td></tr></tbody>
             <tfoot><tr><td>Note</td><td></td><td>a|b</td></tr></tfoot>",
        );
        assert!(text.contains("| Model | Active Params | MMLU |"), "{text}");
        assert!(text.contains("| LLaMA 2 70B | 70B | 64.2% |"), "{text}");
        assert!(text.contains("| Mixtral 8x7B | 13B | 71.5% |"), "{text}");
        assert!(text.contains("| Test | B | $x+y$ |"), "{text}");
        assert!(text.contains(r"| Note |  | a\|b |"), "{text}");
        assert!(!text.contains("wrong"));
    }

    #[test]
    fn excessive_spans_keep_original_cells_without_amplification() {
        let text = convert(
            "<tr><th colspan='999999999999'>Experiment</th><th>Accuracy</th></tr>
             <tr><th>Method A</th><td>96%</td></tr>",
        );
        assert!(text.contains("Experiment"));
        assert!(text.contains("Method A"));
        assert!(text.contains("96%"));
        assert!(text.len() < 256);
    }

    #[test]
    fn nested_tables_do_not_consume_other_cells_and_text_expansion_is_bounded() {
        let nested = convert(
            "<tr><td>A</td><td><table><tr><th>Label</th><td>Value</td></tr></table></td><td>B</td></tr>",
        );
        assert_eq!(
            nested.trim(),
            r"| A | \| Label \| Value \| \| --- \| --- \| | B |
| --- | --- | --- |"
        );

        let payload = "q".repeat(8192);
        let large = convert(&format!(
            "<tr><th colspan='1024'>{payload}</th><td>last</td></tr>"
        ));
        assert!(large.contains("last"));
        assert_eq!(large.matches(&payload).count(), 1);
    }

    #[test]
    fn rows_fully_covered_by_a_span_do_not_shift_later_values() {
        let text = convert("<tr><td rowspan='2'>Both</td></tr><tr></tr><tr><td>Next</td></tr>");
        assert_eq!(text.trim(), "| Both |\n| --- |\n| Both |\n| Next |");
    }

    #[test]
    fn distinguish_captions_from_examples_and_malformed_tables() {
        let grid = "| A | B |\n| --- | --- |\n| 1 | 2 |";
        let text = format!(
        "```md\n{grid}\nTable 1: example\n```\n| a | b |\n| --- | no |\nTable 2: prose\n\nConclusion.\nTable 3: real caption\n{grid}"
    );
        assert_eq!(super::caption_numbers(&text, 32), [3]);
    }

    #[test]
    fn keep_consecutive_captions_above_or_below_their_own_grids() {
        let grid = "| header |\n| --- |\n| row |";
        for text in [
            format!("Table 2: A\n{grid}\nTable 3: B\n{grid}"),
            format!("{grid}\nTable 2: A\n{grid}\nTable 3: B"),
        ] {
            assert_eq!(super::caption_numbers(&text, 32), [2, 3]);
        }
    }
}
