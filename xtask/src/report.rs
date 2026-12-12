//! Timing statistics and the markdown table `bench` prints.

/// Wall times of one tool on one case, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Timing {
    pub median_ms: f64,
    pub min_ms: f64,
}

impl Timing {
    /// The median and minimum of `samples`, which must not be empty.
    pub fn from_samples(samples: &[f64]) -> Self {
        assert!(!samples.is_empty());
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);
        let middle = sorted.len() / 2;
        let median_ms = if sorted.len() % 2 == 1 {
            sorted[middle]
        } else {
            f64::midpoint(sorted[middle - 1], sorted[middle])
        };
        assert!(median_ms >= sorted[0]);
        Self {
            median_ms,
            min_ms: sorted[0],
        }
    }

    pub fn plus(self, other: Self) -> Self {
        Self {
            median_ms: self.median_ms + other.median_ms,
            min_ms: self.min_ms + other.min_ms,
        }
    }

    /// How many times faster this timing is than `slower`, by median.
    pub fn speedup_over(self, slower: Self) -> f64 {
        assert!(self.median_ms > 0.0, "a timed run takes time");
        slower.median_ms / self.median_ms
    }
}

/// One table row: `rg` and each `neog` binary on one case.
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub rg: Timing,
    pub bins: Vec<Timing>,
    /// Bytes of output the case prints, the same for every tool.
    pub output_bytes: usize,
    /// A sum over a preset rather than one case.
    pub summary: bool,
}

fn table_line(cells: &[String]) -> String {
    format!("| {} |", cells.join(" | "))
}

/// Renders the rows as a markdown table, one `median / min / speedup` group per binary.
pub fn render_table(labels: &[String], rows: &[Row]) -> String {
    let mut header: Vec<String> = ["case", "output bytes", "rg median ms", "rg min ms"]
        .map(String::from)
        .to_vec();
    for label in labels {
        header.push(format!("{label} median ms"));
        header.push(format!("{label} min ms"));
        header.push(format!("{label} speedup"));
    }
    let separator = format!("|---|{}", "---:|".repeat(header.len() - 1));
    let mut lines = vec![table_line(&header), separator];
    for row in rows {
        assert_eq!(row.bins.len(), labels.len());
        let name = if row.summary {
            format!("**{}**", row.name)
        } else {
            row.name.clone()
        };
        let mut cells = vec![
            name,
            row.output_bytes.to_string(),
            format!("{:.1}", row.rg.median_ms),
            format!("{:.1}", row.rg.min_ms),
        ];
        for bin in &row.bins {
            cells.push(format!("{:.1}", bin.median_ms));
            cells.push(format!("{:.1}", bin.min_ms));
            cells.push(format!("{:.2}x", bin.speedup_over(row.rg)));
        }
        lines.push(table_line(&cells));
    }
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_and_min_of_odd_and_even_samples() {
        let odd = Timing::from_samples(&[5.0, 1.0, 3.0]);
        assert_eq!((odd.median_ms, odd.min_ms), (3.0, 1.0));
        let even = Timing::from_samples(&[4.0, 2.0, 8.0, 6.0]);
        assert_eq!((even.median_ms, even.min_ms), (5.0, 2.0));
        assert!((Timing::from_samples(&[7.0]).median_ms - 7.0).abs() < 1e-9);
    }

    #[test]
    fn speedup_is_rg_over_ours() {
        let ours = Timing {
            median_ms: 50.0,
            min_ms: 48.0,
        };
        let theirs = Timing {
            median_ms: 100.0,
            min_ms: 90.0,
        };
        assert!((ours.speedup_over(theirs) - 2.0).abs() < 1e-9);
        let sum = ours.plus(theirs);
        assert_eq!((sum.median_ms, sum.min_ms), (150.0, 138.0));
    }

    #[test]
    fn the_table_has_one_group_per_binary() {
        let timing = |ms: f64| Timing {
            median_ms: ms,
            min_ms: ms,
        };
        let rows = [Row {
            name: String::from("dense-match -n"),
            rg: timing(100.0),
            bins: vec![timing(50.0), timing(40.0)],
            output_bytes: 1234,
            summary: false,
        }];
        let labels = [String::from("neog"), String::from("neog-pgo")];
        let table = render_table(&labels, &rows);
        assert!(table.contains(
            "| dense-match -n | 1234 | 100.0 | 100.0 | 50.0 | 50.0 | 2.00x | 40.0 | 40.0 | 2.50x |"
        ));
        assert_eq!(table.lines().count(), 3);
        assert_eq!(table.lines().next().unwrap().matches('|').count(), 11);
    }
}
