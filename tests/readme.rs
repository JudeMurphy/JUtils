// GitHub's phone view is 324 px wide: four short columns, and one number per cell for each tool.
#[test]
fn phone_tables_compare_every_rival() {
    let mut rows = 0;
    let mut ours = 0.0;
    let (mut before, mut tools) = ("", false);
    for line in include_str!("../bench/results.md").lines() {
        let first = !before.starts_with('|');
        before = line;
        if !line.starts_with("| ") {
            continue;
        }
        let plain = line.replace("\\|", "/");
        let cells: Vec<_> = plain
            .trim_matches('|')
            .split('|')
            .map(|s| s.trim().trim_matches('*'))
            .collect();
        assert!(cells.len() == 4 && !line.contains("]("), "{line}");
        if first {
            tools = cells[0] == "Tool";
            assert!(!tools || cells[1..] == ["Time (ms)", "Speed (per s)", "vs JUtils"]);
        }
        // The others compare builds and numbers of agents.
        if first || !tools {
            continue;
        }
        let number = |s: &str| s.replace(',', "").parse::<f64>().expect(line);
        let time = number(cells[1]);
        // The speed is the same measurement, rounded for reading.
        assert!(
            (number(cells[2]) * time / 1000.0 - 1.0).abs() < 0.08,
            "{line}"
        );
        if cells[0] == "JUtils" {
            ours = time;
            assert!(
                ["Fastest", "Tied", "Not first"].contains(&cells[3]),
                "{line}"
            );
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

#[test]
fn readme_numbered_lines_speedup_uses_the_recorded_medians() {
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../bench/utility-results.json")).unwrap();
    let times = &data["tasks"]["number"]["median_us"];
    let ours = times["JUtils"].as_f64().unwrap();
    let ms = ours / 1000.0;
    let ratio = times["macOS"].as_f64().unwrap() / ours;
    assert!(
        include_str!("../README.md")
            .contains(&format!("| {ms:.1} ms | **{ratio:.0}×** vs macOS |"))
    );
}
