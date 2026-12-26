// GitHub's 324 px phone view cut off the extra columns and combined time/ratio cells.
#[test]
fn phone_tables_show_all_utility_results() {
    let mut results = 0;
    let mut by_tool = false;
    for line in include_str!("../README.md")
        .lines()
        .filter(|s| s.starts_with('|'))
    {
        let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        assert!(cells.len() <= 5 && !line.contains("]("), "{line}");
        if matches!(cells[0], "Task" | "Tool") {
            by_tool = cells[0] == "Tool";
            continue;
        }
        if cells[0].starts_with('-') {
            continue;
        }
        for (i, cell) in cells[1..].iter().enumerate() {
            let ours = if by_tool {
                cells[0] == "JUtils"
            } else {
                i == 0
            };
            if ours {
                assert!(cell.trim_matches('*').parse::<f64>().is_ok(), "{line}");
            } else if *cell != "tie" {
                assert!(
                    cell.strip_suffix('×').expect(line).parse::<f64>().is_ok(),
                    "{line}"
                );
            }
            results += 1;
        }
    }
    assert_eq!(results, 5 * 4 + 3 * 4 + 2 * 5);
}
