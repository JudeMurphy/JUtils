//! Refresh the published tables and chart from the same fixed-schema CSVs as the runner.
use crate::{JOBS, cases::*};
use std::{collections::HashMap, fmt::Write, fs, io, path::Path};

#[derive(Clone, Copy)]
struct Row {
    rate: f64,
    median: f64,
    p95: f64,
}
type Data<'a> = HashMap<(&'a str, &'a str, usize), Row>;

fn load<'a>(data: &mut Data<'a>, csv: &'a str, startup: bool) -> io::Result<()> {
    let mut lines = csv.lines();
    let header = if startup {
        crate::STARTUP_HEADER
    } else {
        crate::HEADER
    };
    if lines.next() != Some(header) {
        return Err(io::Error::other(format!("expected CSV header {header}")));
    }
    for line in lines {
        let bad = || io::Error::other(format!("invalid or duplicate measurement {line:?}"));
        let fields: Vec<_> = line.split(',').collect();
        let (name, variant, jobs, metrics) = match fields.as_slice() {
            [v, n, w, _, tail @ ..] if startup => (*w, *v, *n, tail),
            [case, v, n, _, _, tail @ ..] if !startup => (*case, *v, *n, tail),
            _ => return Err(bad()),
        };
        if variant.starts_with("previous") {
            continue;
        }
        let [rate, p50, p95, _, _] = metrics else {
            return Err(bad());
        };
        let number = |s: &str| {
            s.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.)
                .ok_or_else(bad)
        };
        let row = Row {
            rate: number(rate)?,
            median: number(p50)?,
            p95: number(p95)?,
        };
        let key = (name, variant, jobs.parse().map_err(|_| bad())?);
        if row.rate == 0. || data.insert(key, row).is_some() {
            return Err(bad());
        }
    }
    Ok(())
}

fn value(v: f64) -> String {
    let mut text = format!("{v:.1}");
    let mut i = text.len() - 2;
    while i > 3 {
        i -= 3;
        text.insert(i, ',');
    }
    text
}

fn table(readme: &mut String, heading: &str, rows: &str) -> io::Result<()> {
    let bad = || io::Error::other(format!("missing README table for {heading}"));
    let title = readme.find(&format!("\n### {heading}\n")).ok_or_else(bad)?;
    let section = readme[title + 1..].split("\n#").next().ok_or_else(bad)?;
    let sep = title + 1 + section.find("\n| --- ").ok_or_else(bad)? + 1;
    let start = sep + readme[sep..].find('\n').ok_or_else(bad)? + 1;
    let end = start + readme[start..].find("\n\n").ok_or_else(bad)? + 1;
    if !readme[start..end]
        .lines()
        .all(|line| line.starts_with("| "))
    {
        return Err(bad());
    }
    readme.replace_range(start..end, rows);
    Ok(())
}

fn generate(root: &Path, mut readme: String) -> io::Result<(String, String)> {
    let bench = root.join("bench");
    let files = [
        "m4-tools.csv",
        "m4-counts.csv",
        "m4-dense.csv",
        "m4-counts-startup.csv",
    ]
    .map(|name| fs::read_to_string(bench.join(name)));
    let mut data = Data::new();
    for (i, file) in files.iter().enumerate() {
        load(
            &mut data,
            file.as_ref().map_err(|e| io::Error::other(e.to_string()))?,
            i == 3,
        )?;
    }
    let get = |name: &str, label: &str, n| {
        data.get(&(name, label, n))
            .copied()
            .ok_or_else(|| io::Error::other(format!("missing {name} {label} at {n} jobs")))
    };
    let best = |name: &str, n| {
        ["BSD", "GNU", "uutils", "rg", "fd"]
            .iter()
            .filter_map(|label| data.get(&(name, *label, n)).map(|r| r.rate))
            .reduce(f64::max)
            .ok_or_else(|| io::Error::other(format!("no rival for {name} at {n} jobs")))
    };
    let start = readme
        .find("<!-- headline -->")
        .ok_or_else(|| io::Error::other("missing headline"))?
        + "<!-- headline -->".len();
    let end = start
        + readme[start..]
            .find("<!-- end headline -->")
            .ok_or_else(|| io::Error::other("missing end headline"))?;
    let headline = format!(
        "\n\nOn an M4 MacBook Air, JUtils completed **{:.1} nine-command workflows per second** at one job and **{:.1}** at 30 concurrent jobs. [See the workloads](#agent-workflows) or [compare all 13 tools](#utility-throughput).\n\n",
        get("sequence", "batch", 1)?.rate,
        get("sequence", "batch", 30)?.rate
    );
    readme.replace_range(start..end, &headline);

    let mut workflows = String::new();
    let mut startup = String::new();
    let mut bars = vec![];
    for n in JOBS {
        let rate = |name, label| get(name, label, n).map(|r| value(r.rate));
        let batch = get("sequence", "batch", n)?;
        writeln!(
            workflows,
            "| {n} | {} | {} | {} | {} | {} | {:.2}× | {:.1} ms |",
            rate("files", "BSD")?,
            rate("files", "batch")?,
            rate("sequence", "BSD")?,
            rate("sequence", "direct")?,
            value(batch.rate),
            batch.rate / get("sequence", "BSD", n)?.rate,
            batch.p95
        )
        .unwrap();
        writeln!(
            startup,
            "| {n} | {:.3} | {:.3} | {:.3} | {:.3} | {} | {} |",
            get("fresh", "JUtils", n)?.median,
            get("warm", "JUtils", n)?.median,
            get("startup", "BSD", n)?.median,
            get("startup", "JUtils", n)?.median,
            rate("head-batch", "JUtils")?,
            rate("tail-batch", "JUtils")?
        )
        .unwrap();
        bars.push((n, get("awk-code", "JUtils", n)?.rate, best("awk-code", n)?));
    }
    table(&mut readme, "Agent workflows", &workflows)?;
    table(&mut readme, "Startup and short reads", &startup)?;
    for (title, cases, rivals) in [
        (
            "Utility throughput",
            COMMANDS,
            &["BSD", "GNU", "uutils", "Search"][..],
        ),
        (
            "Record counts and case-insensitive search",
            COUNTERS,
            &["BSD", "GNU", "rg"][..],
        ),
        (
            "Git throughput",
            READS,
            &["Apple", "Xcode", "JUtils", "PATH", "pass"][..],
        ),
    ] {
        let mut rows = String::new();
        for &(id, argv) in cases {
            let git = title == "Git throughput";
            let name = if git { format!("git-{id}") } else { id.into() };
            let mut cmd = argv
                .iter()
                .map(|arg| {
                    if arg.contains([' ', '$', '^']) {
                        format!("'{arg}'")
                    } else {
                        arg.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            if id == "tr" {
                cmd.push_str(" < code");
            }
            write!(rows, "| `{cmd}` |").unwrap();
            let rate = get(&name, "JUtils", 1)?.rate;
            if !git {
                write!(rows, " {} |", value(rate)).unwrap();
            }
            for &rival in rivals {
                let key = match rival {
                    "Search" if id == "find" => "fd",
                    "Search" => "rg",
                    _ => rival,
                };
                let cell = data
                    .get(&(name.as_str(), key, 1))
                    .map_or_else(|| "—".into(), |r| value(r.rate));
                write!(rows, " {cell} |").unwrap();
            }
            if !git {
                write!(rows, " {:.2}× |", rate / best(&name, 1)?).unwrap();
            }
            rows.push('\n');
        }
        table(&mut readme, title, &rows)?;
    }
    Ok((readme, chart(&bars)))
}

fn chart(bars: &[(usize, f64, f64)]) -> String {
    let peak = bars.iter().map(|&(_, a, b)| a.max(b)).fold(0., f64::max);
    let limit = 500 * ((peak / 500.) as usize + 1);
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="474" viewBox="0 0 1000 474" role="img" aria-labelledby="title desc">
<title id="title">awk · Count source records</title>
<desc id="desc">Files per second on Apple M4. Paired bars compare JUtils with the fastest rival at 1, 8, 16 and 30 concurrent jobs.</desc>
<rect width="1000" height="474" rx="18" fill="#090e1b"/>
<g font-family="Inter, -apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif" fill="#f5f8ff">
<text x="34" y="48" font-size="28" font-weight="700">awk · Count source records</text>
<text x="34" y="79" font-size="18" fill="#becadc">Files per second · Higher is better</text>
<rect x="578" y="35" width="15" height="15" rx="3" fill="#b9a4ff"/>
<rect x="578" y="64" width="15" height="15" rx="3" fill="#8596b1"/>
<g font-size="18"><text x="605" y="49">JUtils on Apple M4</text>
<text x="605" y="78">Fastest rival at each job count</text></g>
<path d="M34 107H966" stroke="#2b384d"/>
<g font-size="15" font-weight="600" letter-spacing="1.4" fill="#aabace">
<text x="34" y="139">JOBS</text><text x="966" y="139" text-anchor="end">SPEEDUP</text></g>
"##,
    );
    for i in 0..6 {
        let x = 124 + 137 * i;
        writeln!(svg,r##"<path d="M{x} 155V440" stroke="#273246"/><text x="{x}" y="139" text-anchor="middle" font-size="16" fill="#b8c8dc">{}</text>"##,i*limit/5).unwrap();
    }
    for (i, &(n, ours, rival)) in bars.iter().enumerate() {
        let y = 163 + 74 * i;
        writeln!(svg,r#"<text x="57" y="{}" text-anchor="middle" font-size="24" font-weight="600">{n}</text>"#,y+29).unwrap();
        for (top, v, color) in [(y, ours, "#b9a4ff"), (y + 26, rival, "#8596b1")] {
            let width = 685. * v / limit as f64;
            writeln!(svg,r#"<rect x="124" y="{top}" width="{width:.2}" height="18" rx="4" fill="{color}"/><text x="{:.2}" y="{}" font-size="18" fill="{color}">{v:.2}</text>"#,134.+width,top+16).unwrap();
        }
        writeln!(svg,r##"<text x="966" y="{}" text-anchor="end" fill="#b9a4ff" font-size="25" font-weight="700">{:.2}×</text>"##,y+30,ours/rival).unwrap();
    }
    svg.push_str("</g></svg>\n");
    svg
}

pub fn render(root: &Path) -> io::Result<()> {
    let path = root.join("README.md");
    let (doc, svg) = generate(root, fs::read_to_string(&path)?)?;
    fs::write(root.join("bench/counts.svg"), svg)?;
    fs::write(path, doc)
}

#[test]
fn published_results_match_csv() {
    let root = Path::new(crate::ROOT);
    let doc = fs::read_to_string(root.join("README.md")).unwrap();
    let (rendered, svg) = generate(root, doc.clone()).unwrap();
    assert_eq!(rendered, doc);
    assert_eq!(
        svg,
        fs::read_to_string(root.join("bench/counts.svg")).unwrap()
    );
}
