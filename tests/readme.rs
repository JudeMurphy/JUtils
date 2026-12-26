// GitHub's 324 px phone view cut off the extra columns and combined time/ratio cells.
#[test]
fn phone_tables_show_all_utility_results() {
    let mut results = 0;
    for line in include_str!("../README.md")
        .lines()
        .filter(|s| s.starts_with('|'))
    {
        let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        assert!(cells.len() <= 5 && !line.contains("]("), "{line}");
        if cells[0] == "Tool" || cells[0].starts_with('-') {
            continue;
        }
        for cell in &cells[1..] {
            if cells[0] == "**JUtils**" {
                let time = cell.trim_matches('*').strip_suffix(" ms").expect(line);
                assert!(time.parse::<f64>().is_ok(), "{line}");
            } else if *cell != "tie" {
                assert!(
                    cell.strip_suffix('×').expect(line).parse::<f64>().is_ok(),
                    "{line}"
                );
            }
            results += 1;
        }
    }
    assert_eq!(results, 4 * 3 + 4 * 2 + 4 * 3 + 5 * 2);
}
