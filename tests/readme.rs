// GitHub's phone view is 324 px wide: four short columns, one number per cell.
#[test]
fn phone_tables_compare_every_rival() {
    let mut rows = 0;
    let mut ours = 0.0;
    for line in include_str!("../README.md")
        .lines()
        .filter(|s| s.starts_with("| "))
    {
        let cells: Vec<_> = line
            .trim_matches('|')
            .split('|')
            .map(|s| s.trim().trim_matches('*'))
            .collect();
        assert!(cells.len() == 4 && !line.contains("]("), "{line}");
        if cells[0] == "Tool" {
            assert_eq!(cells[1..], ["Time (ms)", "Speed (per s)", "vs JUtils"]);
            continue;
        }
        let number = |s: &str| s.replace(',', "").parse::<f64>().expect(line);
        let time = number(cells[1]);
        // The speed is the same measurement, rounded for reading.
        assert!((number(cells[2]) * time / 1000.0 - 1.0).abs() < 0.08, "{line}");
        if cells[0] == "JUtils" {
            ours = time;
            assert!(["Fastest", "Tied", "Not first"].contains(&cells[3]), "{line}");
        } else if let Some(ratio) = cells[3].strip_suffix("× slower") {
            assert!(number(ratio) >= 1.0 && time >= ours, "{line}");
        } else if let Some(ratio) = cells[3].strip_suffix("× faster") {
            assert!(number(ratio) >= 1.0 && time <= ours, "{line}");
        } else {
            assert_eq!(cells[3], "tie", "{line}");
        }
        rows += 1;
    }
    assert_eq!(rows, 8 * 4 + 2 * 5);
}
