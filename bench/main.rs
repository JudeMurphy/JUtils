//! Run macOS utility comparisons in a private workspace.
mod agents;
mod cases;
mod measure;
mod plans;
#[path = "../tools/process.rs"]
mod process;
mod report;
#[path = "../tools/seed.rs"]
mod seed;

use measure::{Sample, measure};
use seed::Seed;
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const HEADER: &str =
    "case,variant,jobs,samples,first_ms,per_sec,p50_ms,p95_ms,mean_cpu_ms,max_rss_bytes";
const STARTUP_HEADER: &str =
    "variant,jobs,wave,samples,per_sec,p50_ms,p95_ms,mean_cpu_ms,max_rss_bytes";
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const JOBS: [usize; 4] = [1, 8, 16, 30];
const HELP: &str =
    "benchmark [--agents|--fresh-index|--counters|--selectors|--excerpts|--lookups|--lengths|--traversal|--extra|--records|--slices|--filters|--scans|--words|--large]
          [--baseline PATH] [--only CASE ...] [--out PATH]
          [--jobs N ...] [--batches N] [--rounds N]
benchmark --startup [--jobs N ...] [--out PATH]
benchmark --report
Set JUTILS to select a trusted executable. Default: target/release/jutils.";

struct Settings {
    suite: String,
    jobs: Vec<usize>,
    batches: usize,
    rounds: Option<usize>,
    only: Vec<String>,
    out: Option<PathBuf>,
    baseline: Option<String>,
}

fn number(text: &str) -> io::Result<usize> {
    text.parse()
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| io::Error::other(format!("expected a positive integer, got {text:?}")))
}
impl Settings {
    fn parse(args: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut cfg = Self {
            suite: String::new(),
            jobs: JOBS.to_vec(),
            batches: 3,
            rounds: None,
            only: vec![],
            out: None,
            baseline: None,
        };
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let missing = || io::Error::other(format!("missing value for {arg}"));
            match arg.as_str() {
                "--help" | "-h" => {
                    println!("{HELP}");
                    std::process::exit(0);
                }
                "--jobs" | "--only" => {
                    let mut values = vec![];
                    while args.peek().is_some_and(|s| !s.starts_with("--")) {
                        values.push(args.next().unwrap());
                    }
                    if values.is_empty() {
                        return Err(missing());
                    }
                    if arg == "--jobs" {
                        cfg.jobs = values
                            .iter()
                            .map(|v| number(v))
                            .collect::<io::Result<_>>()?;
                    } else {
                        cfg.only = values;
                    }
                }
                "--batches" => cfg.batches = number(&args.next().ok_or_else(missing)?)?,
                "--rounds" => cfg.rounds = Some(number(&args.next().ok_or_else(missing)?)?),
                "--out" => cfg.out = Some(args.next().ok_or_else(missing)?.into()),
                "--baseline" => cfg.baseline = Some(executable(args.next().ok_or_else(missing)?)?),
                "--fresh-index" | "--agents" | "--startup" | "--report" | "--extra"
                | "--records" | "--filters" | "--counters" | "--large" | "--scans" | "--slices"
                | "--words" | "--selectors" | "--excerpts" | "--lookups" | "--lengths"
                | "--traversal"
                    if cfg.suite.is_empty() =>
                {
                    cfg.suite = arg
                }
                _ => {
                    return Err(io::Error::other(format!(
                        "invalid or conflicting option {arg}\n{HELP}"
                    )));
                }
            }
        }
        Ok(cfg)
    }
    fn rounds(&self, jobs: usize) -> usize {
        self.rounds
            .unwrap_or_else(|| 2.max(10_usize.div_ceil(jobs)))
    }

    fn selected(&self, name: &str) -> bool {
        self.only.is_empty() || self.only.iter().any(|s| s == name)
    }
}

fn executable(path: impl AsRef<Path>) -> io::Result<String> {
    path.as_ref()
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("non-UTF8 executable path"))
}

fn command(name: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(name);
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_PAGER", "cat")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_AUTHOR_DATE", "2025-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2025-01-01T00:00:00Z");
    cmd
}

#[derive(Default)]
struct Stats {
    seconds: f64,
    samples: Vec<Sample>,
}
impl Stats {
    fn add(&mut self, (elapsed, rows): (f64, Vec<Sample>)) {
        self.seconds += elapsed;
        self.samples.extend(rows);
    }
    fn rate(&self) -> f64 {
        self.samples.len() as f64 / self.seconds
    }
    fn summary(&mut self) -> String {
        self.samples.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let n = self.samples.len();
        let p50 = (self.samples[(n - 1) / 2].0 + self.samples[n / 2].0) / 2.;
        let p95 = self.samples[(95 * n).div_ceil(100) - 1].0;
        let cpu = self.samples.iter().map(|row| row.1).sum::<f64>() / n as f64;
        let peak = self.samples.iter().map(|row| row.2).max().unwrap();
        format!("{:.3},{p50:.4},{p95:.4},{cpu:.4},{peak}", self.rate())
    }
}

fn startup(cfg: &Settings, dir: &Path, j: &str, out: &mut dyn Write) -> io::Result<()> {
    writeln!(out, "{STARTUP_HEADER}")?;
    let data = fs::read(j)?;
    let empty = dir.join("empty");
    File::create(&empty)?;
    for &jobs in &cfg.jobs {
        let mut fresh = Stats::default();
        let mut warm = Stats::default();
        for i in 0..20 {
            let dest = dir.join(format!("JUtils-{jobs}-{i}"));
            let mut file = File::options()
                .create_new(true)
                .write(true)
                .mode(0o700)
                .open(&dest)?;
            // SAFETY: file owns a live descriptor. F_NOCACHE takes an integer flag.
            if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) } < 0 {
                return Err(io::Error::last_os_error());
            }
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            let plan = [
                executable(&dest)?,
                "cat".into(),
                empty.to_string_lossy().into_owned(),
            ];
            for stats in [&mut fresh, &mut warm] {
                stats.add(measure(jobs, 1, "/dev/null", &plan, false, |name| {
                    command(name, dir)
                })?);
            }
            fs::remove_file(dest)?;
        }
        for (wave, stats) in [("fresh", &mut fresh), ("warm", &mut warm)] {
            writeln!(
                out,
                "JUtils,{jobs},{wave},{},{}",
                stats.samples.len(),
                stats.summary()
            )?;
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let cfg = Settings::parse(env::args().skip(1))?;
    let root = Path::new(ROOT);
    if cfg.suite == "--report" {
        return report::render(root);
    }
    let j = executable(
        env::var_os("JUTILS")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target/release/jutils")),
    )?;
    fs::create_dir_all(root.join("target"))?;
    let tmp = tempfile::tempdir_in(root.join("target"))?;
    let dir = tmp.path();
    let mut results = Vec::new();
    if matches!(cfg.suite.as_str(), "--startup" | "--agents") {
        if cfg.suite == "--agents" {
            agents::run(&cfg, dir, &j, &mut results)?
        } else {
            startup(&cfg, dir, &j, &mut results)?;
        }
        return match &cfg.out {
            Some(file) => fs::write(file, results),
            None => io::stdout().write_all(&results),
        };
    }
    let matrix = plans::matrix(&cfg, dir, &j)?;
    let drain = matches!(
        cfg.suite.as_str(),
        "--counters" | "--selectors" | "--excerpts" | "--lookups" | "--lengths" | "--traversal"
    );
    let mut rng = Seed::new(431);
    writeln!(results, "{HEADER}")?;
    for (name, plans) in matrix {
        let source = dir.join(plans::stdin_file(&name));
        let source = source.to_str().unwrap();
        let run = |jobs, rounds, index: usize| {
            measure(jobs, rounds, source, &plans[index].1, drain, |exe| {
                command(exe, dir)
            })
        };
        let mut first = vec![];
        let mut expected = None;
        for (i, (label, plan)) in plans.iter().enumerate() {
            first.push(run(1, 1, i)?.1[0].0);
            let mut bytes = plans::verify(plan, dir, source)?;
            if name == "find" || name.starts_with("find-") {
                let mut lines: Vec<_> = bytes.split(|&b| b == b'\n').collect();
                lines.sort_unstable();
                bytes = lines.join(&b'\n');
            }
            match &expected {
                None => expected = Some(bytes),
                Some(reference) if *reference != bytes => {
                    return Err(io::Error::other(format!(
                        "output differs for {name} {label}"
                    )));
                }
                _ => (),
            }
        }
        drop(expected);
        if !cfg.selected(&name) {
            continue;
        }
        for &jobs in &cfg.jobs {
            let mut stats: Vec<_> = plans.iter().map(|_| Stats::default()).collect();
            let mut order: Vec<_> = (0..plans.len()).collect();
            for _ in 0..cfg.batches {
                rng.shuffle(&mut order);
                for &i in &order {
                    stats[i].add(run(jobs, cfg.rounds(jobs), i)?);
                }
            }
            print!("{name} {jobs}");
            for (i, (variant, _)) in plans.iter().enumerate() {
                let stats = &mut stats[i];
                writeln!(
                    results,
                    "{name},{variant},{jobs},{},{:.4},{}",
                    stats.samples.len(),
                    first[i],
                    stats.summary()
                )?;
                print!(" {variant}={:.1}", stats.rate());
            }
            println!();
        }
    }
    fs::write(
        cfg.out.unwrap_or_else(|| root.join("target/bench.csv")),
        results,
    )
}

#[test]
fn percentiles_and_options() {
    let default = Settings::parse(std::iter::empty()).unwrap();
    assert_eq!(default.rounds(1), 10);
    assert_eq!(default.rounds(30), 2);
    let single =
        Settings::parse(["--lookups", "--rounds", "1"].into_iter().map(String::from)).unwrap();
    assert_eq!(single.rounds(1), 1);
    let mut stats = Stats::default();
    stats.add((0.5, vec![(3., 5., 7), (1., 1., 2)]));
    assert_eq!(stats.summary(), "4.000,2.0000,3.0000,3.0000,7");
    for args in [
        ["--jobs", "0"],
        ["--rounds", "0"],
        ["--counters", "--words"],
        ["--only", "--large"],
    ] {
        assert!(Settings::parse(args.into_iter().map(String::from)).is_err());
    }
}
