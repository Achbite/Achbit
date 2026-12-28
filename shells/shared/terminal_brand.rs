/// Two rows, nine terminal cells each. Both terminal shells use the same mark.
pub const AC_MARK: [&str; 2] = ["▄▀▀▄ ▄▀▀▀", "█▀▀█ ▀▄▄▄"];

#[derive(Clone, Copy)]
pub enum Stroke {
    Normal,
    Solid,
    Inverse,
}

// The combining low line extends the lower half block into the line gap
// without widening the cell or filling its top corners. In reverse video
// it also clears the extra strip under C. Keep the horizontal bars plain.
const JOINED_HALF: &str = "▄\u{332}";

pub fn mark_cells(row: &'static str) -> impl Iterator<Item = (&'static str, Stroke)> {
    row.char_indices()
        .enumerate()
        .map(move |(col, (i, ch))| match (col, ch) {
            (0 | 3 | 5, '▄') => (JOINED_HALF, Stroke::Normal),
            (_, '█') => ("█", Stroke::Solid),
            (5, '▀') => (JOINED_HALF, Stroke::Inverse),
            _ => (&row[i..i + ch.len_utf8()], Stroke::Normal),
        })
}
