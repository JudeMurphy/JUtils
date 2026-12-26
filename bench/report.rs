//! Refresh the published tables and chart from the same fixed-schema CSVs as the runner.
use crate::{JOBS, cases::*};
use std::{collections::HashMap, fmt::Write, fs, io, path::Path};

const REPORT: &str = "docs/benchmarks.md";

#[derive(Clone, Copy)]
struct Row {
    rate: f64,
    median: f64,
    p95: f64,
    peak_mib: f64,
    cpu_ms: f64,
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
        let [rate, p50, p95, cpu, rss] = metrics else {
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
            peak_mib: number(rss)? / 1_048_576.,
            cpu_ms: number(cpu)?,
        };
        let key = (name, variant, jobs.parse().map_err(|_| bad())?);
        if row.rate == 0. || data.insert(key, row).is_some() {
            return Err(bad());
        }
    }
    Ok(())
}

fn value(v: f64) -> String {
    if v < 10.0 {
        return format!("{v:.3}");
    }
    let mut text = format!("{v:.1}");
    let mut i = text.len() - 2;
    while i > 3 {
        i -= 3;
        text.insert(i, ',');
    }
    text
}

fn table(readme: &mut String, heading: &str, rows: &str) -> io::Result<()> {
    let bad = || io::Error::other(format!("missing benchmark table for {heading}"));
    let title = if heading.is_empty() {
        0
    } else {
        readme.find(&format!("\n### {heading}\n")).ok_or_else(bad)?
    };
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
        "m4-agents.csv",
        "m4-tools.csv",
        "m4-counts.csv",
        "m4-dense.csv",
        "m4-stream.csv",
        "m4-selectors.csv",
        "m4-excerpts.csv",
        "m4-lookups.csv",
        "m4-directories.csv",
        "m4-lengths.csv",
        "m4-length-scale.csv",
        "m4-navigation.csv",
        "m4-discovery.csv",
        "m4-numbered.csv",
        "m4-counts-startup.csv",
    ]
    .map(|name| fs::read_to_string(bench.join(name)));
    let mut data = Data::new();
    for (i, file) in files.iter().enumerate() {
        load(
            &mut data,
            file.as_ref().map_err(|e| io::Error::other(e.to_string()))?,
            i + 1 == files.len(),
        )?;
    }
    let get = |name: &str, label: &str, n| {
        data.get(&(name, label, n))
            .copied()
            .ok_or_else(|| io::Error::other(format!("missing {name} {label} at {n} jobs")))
    };
    let best = |name: &str, n| {
        ["BSD", "GNU", "uutils", "rg", "fd", "mixed"]
            .iter()
            .filter_map(|label| data.get(&(name, *label, n)).map(|r| r.rate))
            .reduce(f64::max)
            .ok_or_else(|| io::Error::other(format!("no rival for {name} at {n} jobs")))
    };
    let mut summary = String::new();
    let diff = get("diff-edit", "JUtils", 1)?.rate;
    writeln!(summary, "| [Unified diff, one changed line](#file-and-process-commands) | **{} files/s** | {:.2}× macOS diff · {:.2}× GNU diff |",value(diff),diff/get("diff-edit","BSD",1)?.rate,diff/get("diff-edit","GNU",1)?.rate).unwrap();
    let numbered = get("cat-window", "JUtils", 1)?.rate;
    writeln!(summary,"| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **{numbered:.1} files/s** | {:.2}× macOS cat + sed · {:.2}× GNU cat + sed |", numbered/get("cat-window","BSD",1)?.rate, numbered/get("cat-window","GNU",1)?.rate).unwrap();
    for (case, order) in [("sort-cycling", "cycling"), ("sort-shuffled", "shuffled")] {
        let rate = get(case, "JUtils", 1)?.rate;
        writeln!(
            summary,
            "| [Deduplicate 1.2M paths, {order}](#filtering-and-deduplication) | **{} files/s** | {:.2}× macOS sort · {:.2}× GNU sort |",
            value(rate), rate / get(case, "BSD", 1)?.rate, rate / get(case, "GNU", 1)?.rate
        ).unwrap();
    }
    let inspect = get("inspect", "JUtils", 30)?.rate;
    writeln!(summary,"| [Six path checks, 30 jobs](#path-checks-in-one-process) | **{} runs/s** | {:.2}× macOS utilities |", value(inspect), inspect/get("inspect","BSD",30)?.rate).unwrap();
    let review = get("review", "JUtils", 30)?.rate;
    writeln!(
        summary,
        "| [Review six reads, 30 jobs](#concurrent-file-and-process-commands) | **{} runs/s** | {:.2}× macOS tools · {:.2}× GNU diff, ripgrep and four macOS tools |",
        value(review), review / get("review", "BSD", 30)?.rate, review / get("review", "mixed", 30)?.rate
    ).unwrap();
    let files = get("files", "batch", 30)?.rate;
    writeln!(
        summary,
        "| [Seven file reads, 30 jobs](#agent-workflows) | **{} runs/s** | {:.2}× macOS utilities |",
        value(files), files / get("files", "BSD", 30)?.rate
    ).unwrap();
    let git = get("sequence", "batch", 30)?.rate;
    writeln!(summary,"| [Inspect files and Git, 30 jobs](#agent-workflows) | **{} runs/s** | {:.2}× macOS tools and Apple Git |", value(git), git/get("sequence","BSD",30)?.rate).unwrap();
    table(&mut readme, "", &summary)?;
    let start = readme
        .find("<!-- headline -->")
        .ok_or_else(|| io::Error::other("missing headline"))?
        + "<!-- headline -->".len();
    let end = start
        + readme[start..]
            .find("<!-- end headline -->")
            .ok_or_else(|| io::Error::other("missing end headline"))?;
    let single = get("sequence", "batch", 1)?.rate;
    let parallel = get("sequence", "batch", 30)?.rate;
    let headline = format!(
        "\n\nOn an M4 MacBook Air, JUtils ran **{single:.1} nine-command workflows per second** at one job and **{parallel:.1}** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **{:.2}× at one job** and **{:.2}× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).\n\n",
        single / get("sequence", "BSD", 1)?.rate,
        parallel / get("sequence", "BSD", 30)?.rate
    );
    readme.replace_range(start..end, &headline);

    let mut singles = String::new();
    let mut parallel_rows = String::new();
    for (id, label) in [
        ("diff-equal", "`diff -q` equal"),
        ("diff-brief", "`diff -q` changed"),
        ("diff-edit", "`diff -u` changed"),
        ("ps", "`ps` one PID"),
        ("cp", "`cp -c`"),
        ("mkdir", "`mkdir`"),
        ("rm", "`rm -f`"),
        ("mkdir-many", "`mkdir` × 32 paths"),
        ("rm-many", "`rm -f` × 32 paths"),
        ("stage", "Stage and clean up"),
        ("review", "Review six reads"),
    ] {
        let rate = |n| get(id, "JUtils", n).map(|row| value(row.rate));
        let entry = |key| {
            data.get(&(id, key, 1))
                .map_or_else(|| "—".to_string(), |r| value(r.rate))
        };
        writeln!(
            singles,
            "| {label} | {} | {} | {} | {} | {} | {:.2}× |",
            rate(1)?,
            entry("BSD"),
            entry("GNU"),
            entry("uutils"),
            entry("mixed"),
            get(id, "JUtils", 1)?.rate / best(id, 1)?
        )
        .unwrap();
        let r = get(id, "JUtils", 30)?;
        writeln!(
            parallel_rows,
            "| {label} | {} | {} | {} | {:.2}× | {:.2} | {:.2} | {:.2} | {:.2} |",
            rate(8)?,
            rate(16)?,
            rate(30)?,
            r.rate / best(id, 30)?,
            r.p95,
            r.cpu_ms,
            r.rate * r.cpu_ms / 1000.,
            r.peak_mib
        )
        .unwrap();
    }
    table(&mut readme, "File and process commands", &singles)?;
    table(
        &mut readme,
        "Concurrent file and process commands",
        &parallel_rows,
    )?;
    let mut workflows = String::new();
    let mut inspection = String::new();
    let mut pipelines = String::new();
    let mut startup = String::new();
    let mut bars = vec![];
    for n in JOBS {
        let rate = |name, label| get(name, label, n).map(|r| value(r.rate));
        let inspect = get("inspect", "JUtils", n)?;
        writeln!(
            inspection,
            "| {n} | {} | {} | {} | {} | {:.2}× | {:.2} ms |",
            value(inspect.rate),
            rate("inspect", "BSD")?,
            rate("inspect", "GNU")?,
            rate("inspect", "uutils")?,
            inspect.rate / best("inspect", n)?,
            inspect.p95
        )
        .unwrap();
        let pipeline = get("pipeline", "JUtils", n)?;
        let native = get("pipeline", "BSD", n)?;
        writeln!(
            pipelines,
            "| {n} | {} | {} | {:.2}× | {:.2} ms | {:.2} ms |",
            value(native.rate),
            value(pipeline.rate),
            pipeline.rate / native.rate,
            native.p95,
            pipeline.p95
        )
        .unwrap();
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
        bars.push((
            n,
            [
                get("awk-code", "JUtils", n)?.rate,
                get("awk-code", "GNU", n)?.rate,
                get("awk-code", "BSD", n)?.rate,
            ],
        ));
    }
    table(&mut readme, "Agent workflows", &workflows)?;
    table(&mut readme, "Path checks in one process", &inspection)?;
    table(&mut readme, "Pipeline throughput", &pipelines)?;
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
            "Filtering and deduplication",
            SELECTORS,
            &["BSD", "GNU", "uutils"][..],
        ),
        (
            "Record excerpts and anchors",
            EXCERPTS,
            &["BSD", "GNU", "rg"][..],
        ),
        (
            "Field lookups and line numbers",
            LOOKUPS,
            &["BSD", "GNU", "uutils", "Search"][..],
        ),
        ("Record lengths", LENGTHS, &["BSD", "GNU"][..]),
        (
            "Repository traversal",
            TRAVERSAL,
            &["BSD", "GNU", "uutils", "Search"][..],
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
                    if arg.starts_with('/') || arg.contains([' ', '$', '^', '>', '<', '*']) {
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
            let ours = get(&name, "JUtils", 1)?;
            if !git {
                write!(rows, " {} |", value(ours.rate)).unwrap();
            }
            for &rival in rivals {
                let key = match rival {
                    "Search" if id == "find" || id.starts_with("find-") => "fd",
                    "Search" => "rg",
                    _ => rival,
                };
                let cell = data
                    .get(&(name.as_str(), key, 1))
                    .map_or_else(|| "—".into(), |r| value(r.rate));
                write!(rows, " {cell} |").unwrap();
            }
            if !git {
                write!(rows, " {:.2}× |", ours.rate / best(&name, 1)?).unwrap();
            }
            if title == "Filtering and deduplication" {
                write!(rows, " {:.2} |", ours.peak_mib).unwrap();
            }
            rows.push('\n');
        }
        table(&mut readme, title, &rows)?;
    }
    let mut description = String::from(
        "JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk.",
    );
    for (n, [ours, gnu, bsd]) in &bars {
        let jobs = if *n == 1 { "job" } else { "jobs" };
        write!(
            description,
            " At {n} {jobs}, {:.2}× GNU awk and {:.2}× macOS awk.",
            ours / gnu,
            ours / bsd
        )
        .unwrap();
    }
    let mut panels = Vec::new();
    for (id, tool, label) in [
        ("cat-window", "cat + sed", "21 numbered lines in 112 MiB"),
        ("nl-window", "nl + sed", "21 numbered lines in 112 MiB"),
    ] {
        let rate = get(id, "JUtils", 1)?.rate;
        let gnu = rate / get(id, "GNU", 1)?.rate;
        let bsd = rate / get(id, "BSD", 1)?.rate;
        write!(description, " {label} at one job, {rate:.1} files per second, {gnu:.2}× GNU {tool} and {bsd:.2}× macOS {tool}.").unwrap();
        panels.push((label, tool, [rate, gnu, bsd]));
    }
    let image = readme
        .lines()
        .find(|line| line.starts_with("![") && line.ends_with("](../bench/counts.svg)"))
        .ok_or_else(|| io::Error::other("missing benchmark counts chart"))?;
    readme = readme.replacen(image, &format!("![{description}](../bench/counts.svg)"), 1);
    Ok((readme, chart(&bars, &description, &panels)))
}

fn chart(
    bars: &[(usize, [f64; 3])],
    description: &str,
    panels: &[(&str, &str, [f64; 3])],
) -> String {
    let peak = bars
        .iter()
        .flat_map(|(_, rates)| rates)
        .copied()
        .fold(0., f64::max);
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="864" viewBox="0 0 1000 864" role="img" aria-labelledby="title desc">
<title id="title">JUtils throughput compared with GNU and macOS awk, cat, nl and sed</title>
<desc id="desc">{description}</desc>
<!-- Sources: bench/m4-counts.csv (awk-code), bench/m4-numbered.csv (cat-window, nl-window) -->
<rect width="1000" height="864" rx="20" fill="#090e1b"/>
<g font-family="Inter, -apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif" fill="#f5f8ff" style="font-variant-numeric:tabular-nums">
<text x="36" y="55" font-size="33" font-weight="700"><tspan fill="#b9a4ff">JUtils</tspan><tspan fill="#667998">  /  </tspan>Record counts and excerpts</text>
<text x="36" y="89" font-size="20" fill="#becadc">Count records in 1.75 MiB of source  ·  Higher throughput is better</text>
<g transform="translate(819 27)">
<rect width="145" height="34" rx="7" fill="#b9a4ff" fill-opacity=".10"/>
<text x="73" y="23" text-anchor="middle" font-size="16" letter-spacing="1.5" font-weight="700" fill="#b9a4ff">APPLE M4</text>
</g>
<path d="M36 113H964" stroke="#2b384d"/>
<g font-size="16" letter-spacing="1.1" font-weight="600" fill="#b4c4db">
<text x="36" y="148">JOBS</text>
<text x="138" y="148">COMMAND</text>
<text x="310" y="148">FILES PER SECOND</text>
<text x="964" y="148" text-anchor="end">JUTILS SPEEDUP</text>
</g>
"##,
    );
    let series = [
        ("JUtils", "#b9a4ff"),
        ("GNU awk", "#98b4d8"),
        ("macOS awk", "#8496b3"),
    ];
    for (i, (jobs, rates)) in bars.iter().enumerate() {
        let top = 179 + i * 116;
        if i > 0 {
            writeln!(
                svg,
                r##"<path d="M36 {}H964" stroke="#2b384d"/>"##,
                top - 26
            )
            .unwrap();
        }
        writeln!(svg,r#"<text x="60" y="{}" text-anchor="middle" font-size="27" font-weight="700">{jobs}</text>"#,top+40).unwrap();
        for (j, (name, color)) in series.iter().enumerate() {
            let y = top + j * 32;
            let rate = rates[j];
            let width = 365. * rate / peak;
            let label = if j == 0 { *color } else { "#d3deef" };
            writeln!(
                svg,
                r##"<g transform="translate(0 {y})">
<text x="138" y="7" fill="{label}" font-size="21" font-weight="600">{name}</text>
<rect x="310" y="-7" width="365" height="14" rx="3" fill="#1b2538"/>
<rect x="310" y="-7" width="{width:.2}" height="14" rx="3" fill="{color}"/>
<text x="789" y="7" text-anchor="end" font-size="21" fill="{label}">{}</text>"##,
                value(rate)
            )
            .unwrap();
            if j != 0 {
                writeln!(svg,r##"<text x="964" y="8" font-size="24" font-weight="700" text-anchor="end" fill="#b9a4ff">{:.2}×</text>"##,rates[0]/rate).unwrap();
            }
            svg.push_str("</g>\n");
        }
    }
    for (i, (label, tool, [rate, gnu, bsd])) in panels.iter().enumerate() {
        let offset = 110 * i;
        writeln!(
            svg,
            r##"<g transform="translate(0 {offset})">
<rect x="28" y="629" width="944" height="99" rx="12" fill="#1b1c35"/>
<g font-size="18" font-weight="600" fill="#c8d2e4">
<text x="52" y="663">{label}  ·  1 job</text>
<text x="560" y="663" text-anchor="middle">vs GNU {tool}</text>
<text x="835" y="663" text-anchor="middle">vs macOS {tool}</text>
</g>
<g font-size="30" font-weight="700" fill="#b9a4ff">
<text x="52" y="705">{rate:.1} files/s</text>
<text x="560" y="705" text-anchor="middle">{gnu:.2}×</text>
<text x="835" y="705" text-anchor="middle">{bsd:.2}×</text>
</g>
</g>"##
        )
        .unwrap();
    }
    svg.push_str("</g></svg>\n");
    svg
}

fn sessions(readme: &mut String, root: &Path) -> io::Result<String> {
    let mut rates = HashMap::new();
    let sessions = fs::read_to_string(root.join("bench/m4-sessions.csv"))?;
    let core = fs::read_to_string(root.join("bench/m4-core.csv"))?;
    for line in sessions.lines().skip(1).chain(core.lines().skip(1)) {
        let invalid = || io::Error::other(format!("invalid session measurement {line}"));
        let cols: Vec<_> = line.split(',').collect();
        if cols.len() != 14 {
            return Err(invalid());
        }
        let rate = cols[10].parse::<f64>().map_err(|_| invalid())?;
        let key = (
            cols[0],
            cols[1],
            cols[2].parse::<usize>().map_err(|_| invalid())?,
        );
        if rate <= 0. || !rate.is_finite() || rates.insert(key, rate).is_some() {
            return Err(invalid());
        }
    }
    let get = |case: &str, route: &str, jobs| {
        rates
            .get(&(case, route, jobs))
            .copied()
            .ok_or_else(|| io::Error::other(format!("missing {case} {route} at {jobs} sessions")))
    };
    let mut rows = String::new();
    for (case, task, route, baseline) in [
        ("preview", "First three lines", "macOS", "macOS head"),
        ("review", "Five file reads", "batch", "JUtils batch"),
        ("files", "List 128 paths", "rg", "ripgrep"),
        ("search", "One literal", "rg", "ripgrep"),
        ("symbols", "Eight literals", "rg", "ripgrep"),
        ("many", "256 literals", "rg", "ripgrep"),
        ("understand", "Code context", "cli", "fresh JUtils"),
        (
            "context8",
            "Eight code lookups",
            "separate",
            "separate worker requests",
        ),
        ("impact", "Git impact", "cli", "fresh JUtils"),
        ("objects", "Check eight objects", "git-batch", "Git batch"),
        (
            "checkout",
            "Five reads + status + diff",
            "macOS-git",
            "macOS + Git",
        ),
    ] {
        write!(rows, "| {task} |").unwrap();
        for jobs in [1, 8, 16, 30, 100] {
            write!(rows, " {} |", value(get(case, "worker", jobs)?)).unwrap();
        }
        let ratio = get(case, "worker", 100)? / get(case, route, 100)?;
        writeln!(rows, " {ratio:.2}× {baseline} |").unwrap();
    }
    table(readme, "Session throughput", &rows)?;

    let worker = get("review", "worker", 100)?;
    let batch = get("review", "batch", 100)?;
    let mac = get("review", "macOS", 100)?;
    let peak = worker.max(batch).max(mac);
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="302" viewBox="0 0 1000 302" role="img" aria-labelledby="title desc">
<title id="title">JUtils file reviews per second with 100 sessions</title>
<desc id="desc">The worker delivers {:.2}× the throughput of macOS utilities and {:.2}× JUtils batch with process startup included.</desc>
<rect width="1000" height="302" rx="20" fill="#090e1b"/>
<g font-family="Inter, -apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif" fill="#f5f8ff" style="font-variant-numeric:tabular-nums">
<text x="36" y="54" font-size="32" font-weight="700"><tspan fill="#b9a4ff">JUtils</tspan><tspan fill="#667998">  /  </tspan>100 concurrent sessions</text>
<text x="964" y="51" text-anchor="end" font-size="18" letter-spacing="1.4" font-weight="700" fill="#b9a4ff">APPLE M4</text>
<text x="36" y="92" font-size="20" fill="#becadc">Five reads per file review  ·  Reviews per second including startup  ·  Higher is better</text>
<text x="964" y="92" text-anchor="end" font-size="16" letter-spacing="1" font-weight="600" fill="#b4c4db">WORKER SPEEDUP</text>
<path d="M36 115H964" stroke="#2b384d"/>
"##,
        worker / mac,
        worker / batch
    );
    for (label, rate, y, color) in [
        ("JUtils worker", worker, 159, "#b9a4ff"),
        ("JUtils batch", batch, 211, "#94c6ff"),
        ("macOS tools", mac, 263, "#90a3be"),
    ] {
        let ratio = if rate == worker {
            String::new()
        } else {
            format!("{:.2}×", worker / rate)
        };
        writeln!(
            svg,
            r##"<g transform="translate(36 {y})" font-size="23" font-weight="600">
<text>{label}</text>
<rect x="182" y="-19" width="466" height="22" rx="5" fill="#1b263a"/>
<rect x="182" y="-19" width="{:.2}" height="22" rx="5" fill="{color}"/>
<text x="790" text-anchor="end">{}</text>
<text x="928" text-anchor="end" fill="#b9a4ff">{ratio}</text>
</g>"##,
            466. * rate / peak,
            value(rate)
        )
        .unwrap();
    }
    svg.push_str("</g></svg>\n");
    Ok(svg)
}

pub fn render(root: &Path) -> io::Result<()> {
    let path = root.join(REPORT);
    let (mut doc, svg) = generate(root, fs::read_to_string(&path)?)?;
    let agent = sessions(&mut doc, root)?;
    fs::write(root.join("bench/sessions.svg"), agent)?;
    fs::write(root.join("bench/counts.svg"), svg)?;
    fs::write(path, doc)
}

#[test]
fn published_results_match_csv() {
    let root = Path::new(crate::ROOT);
    let doc = fs::read_to_string(root.join(REPORT)).unwrap();
    let (mut rendered, svg) = generate(root, doc.clone()).unwrap();
    let agent = sessions(&mut rendered, root).unwrap();
    assert_eq!(
        agent,
        fs::read_to_string(root.join("bench/sessions.svg")).unwrap()
    );
    assert_eq!(rendered, doc);
    assert_eq!(
        svg,
        fs::read_to_string(root.join("bench/counts.svg")).unwrap()
    );
}
