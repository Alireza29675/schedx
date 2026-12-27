//! Plain text tables: aligned columns, long cells cut.

const GAP: &str = "  ";

pub struct Table {
    header: Vec<&'static str>,
    /// Widest allowed cell per column.
    limits: Vec<usize>,
    rows: Vec<Vec<String>>,
}

impl Table {
    /// Columns as pairs of title and maximum width.
    pub fn new(columns: &[(&'static str, usize)]) -> Self {
        Self {
            header: columns.iter().map(|(title, _)| *title).collect(),
            limits: columns.iter().map(|(_, limit)| *limit).collect(),
            rows: Vec::new(),
        }
    }

    pub fn row(&mut self, cells: Vec<String>) {
        let cells = cells
            .into_iter()
            .zip(&self.limits)
            .map(|(cell, limit)| truncate(&cell, *limit))
            .collect();
        self.rows.push(cells);
    }

    pub fn render(&self) -> String {
        let header: Vec<String> = self.header.iter().map(ToString::to_string).collect();
        let lines: Vec<&Vec<String>> = std::iter::once(&header).chain(&self.rows).collect();
        let widths: Vec<usize> = (0..header.len())
            .map(|column| {
                lines
                    .iter()
                    .map(|line| width(&line[column]))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        lines
            .iter()
            .map(|line| {
                let cells: Vec<String> = line
                    .iter()
                    .zip(&widths)
                    .map(|(cell, column)| format!("{cell}{}", " ".repeat(column - width(cell))))
                    .collect();
                cells.join(GAP).trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn width(text: &str) -> usize {
    text.chars().count()
}

/// Cut a text to at most `limit` characters.
pub fn truncate(text: &str, limit: usize) -> String {
    let text = text.replace(['\n', '\t'], " ");
    if width(&text) <= limit {
        return text;
    }
    let mut cut: String = text.chars().take(limit.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_and_cuts_by_characters() {
        let mut table = Table::new(&[("NAME", 6), ("X", 10)]);
        table.row(vec!["پشتیبان‌گیری".to_string(), "1".to_string()]);
        table.row(vec!["é".to_string(), String::new()]);
        let text = table.render();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "NAME    X");
        assert_eq!(lines[1].chars().count(), 9);
        assert!(lines[1].contains("…  1"));
        assert_eq!(lines[2], "é");
    }
}
