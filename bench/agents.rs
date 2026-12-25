//! Each timed mutation starts in its own directory. Setup and checks are untimed.
use crate::{HEADER, Seed, Settings, Stats, command, measure, plans};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

struct Case<'a> {
    name: &'static str,
    steps: Vec<Vec<&'a str>>,
    status: i32,
    writes: bool,
}

impl Case<'_> {
    fn plan(&self, j: Option<&str>, alt: Option<&str>) -> Vec<String> {
        let batch = j.is_some() && self.name == "review";
        let mut plan = Vec::new();
        if batch {
            plan.extend([j.unwrap().to_owned(), "batch".into()]);
        }
        for (i, step) in self.steps.iter().enumerate() {
            if i > 0 {
                plan.push(if batch { ":::".into() } else { ";".into() });
            }
            if !batch && let Some(j) = j {
                plan.push(j.to_owned());
            }
            let tool = step[0];
            plan.push(if j.is_some() {
                tool.to_owned()
            } else if let Some(other) = alt {
                other.to_owned()
            } else if matches!(tool, "cp" | "mkdir" | "rm" | "ps" | "cat") {
                format!("/bin/{tool}")
            } else {
                format!("/usr/bin/{tool}")
            });
            for arg in &step[1..] {
                plan.push(if tool == "cp" && alt.is_some() && *arg == "-c" {
                    "--reflink=always".into()
                } else {
                    arg.to_string()
                });
            }
        }
        plan
    }

    fn prepare(&self, dir: &Path, n: usize) -> io::Result<Vec<PathBuf>> {
        (0..if self.writes { n } else { 1 })
            .map(|i| {
                let path = dir.join(i.to_string());
                fs::create_dir(&path)?;
                if self.name == "rm" || self.name == "rm-many" {
                    for name in &self.steps[0][2..] {
                        fs::write(path.join(name), b"artifact")?;
                    }
                }
                Ok(path)
            })
            .collect()
    }

    fn check(&self, paths: &[PathBuf]) -> io::Result<()> {
        for dir in paths {
            let dst = dir.join("out");
            let valid = match self.name {
                "mkdir" | "mkdir-many" => self.steps[0][1..]
                    .iter()
                    .all(|name| dir.join(name).is_dir()),
                "rm" | "rm-many" => fs::read_dir(dir)?.next().is_none(),
                "stage" => dst.is_dir() && !dst.join("copy").try_exists()?,
                "cp" => dst.is_file() && fs::read(dst)? == fs::read(dir.join("../source"))?,
                _ => true,
            };
            if !valid {
                return Err(io::Error::other(format!(
                    "wrong filesystem result in {}",
                    self.name
                )));
            }
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }
    fn verify(&self, dir: &Path, plan: &[String]) -> io::Result<Vec<u8>> {
        let paths = self.prepare(dir, 1)?;
        let mut bytes = Vec::new();
        for step in plan.split(|s| s == ";") {
            let output = command(&step[0], &paths[0]).args(&step[1..]).output()?;
            if output.status.code() != Some(self.status) || !output.stderr.is_empty() {
                return Err(io::Error::other(format!("{step:?}: {output:?}")));
            }
            bytes.extend(output.stdout);
        }
        self.check(&paths)?;
        Ok(bytes)
    }
    fn time(
        &self,
        dir: &Path,
        plan: &[String],
        jobs: usize,
        rounds: usize,
    ) -> io::Result<(f64, Vec<measure::Sample>)> {
        let paths = self.prepare(
            dir,
            jobs.checked_mul(rounds)
                .ok_or_else(|| io::Error::other("too many operations"))?,
        )?;
        let result = measure::workers(jobs, rounds, |index| {
            let cwd = &paths[if self.writes { index } else { 0 }];
            measure::sequence(plan, self.status, "/dev/null", true, &|exe| {
                command(exe, cwd)
            })
        })?;
        self.check(&paths)?;
        Ok(result)
    }
}

pub(super) fn run(cfg: &Settings, dir: &Path, j: &str, out: &mut dyn Write) -> io::Result<()> {
    let pid = std::process::id().to_string();
    let ps = vec!["ps", "-p", &pid, "-o", "pid=,ppid=,pgid="];
    let same = vec!["diff", "-q", "../source", "../copy"];
    let mut source = Vec::new();
    for i in 0..131072 {
        writeln!(
            source,
            "pub const ITEM_{i:06}: &str = \"src/package_{i:06}/lib.rs\";"
        )?;
    }
    fs::write(dir.join("source"), &source)?;
    fs::write(dir.join("copy"), &source)?;
    let middle = source.len() / 2;
    source[middle + 10] = b'X';
    fs::write(dir.join("edited"), source)?;
    let one = |name, step, status, writes| Case {
        name,
        steps: vec![step],
        status,
        writes,
    };
    let paths: Vec<_> = (0..32).map(|i| format!("item-{i}")).collect();
    let mut mkdir = vec!["mkdir"];
    let mut rm = vec!["rm", "-f"];
    mkdir.extend(paths.iter().map(String::as_str));
    rm.extend(paths.iter().map(String::as_str));
    let cases = [
        one("diff-equal", same.clone(), 0, false),
        one(
            "diff-brief",
            vec!["diff", "-q", "../source", "../edited"],
            1,
            false,
        ),
        one(
            "diff-edit",
            vec![
                "diff",
                "-u",
                "-L",
                "old",
                "-L",
                "new",
                "../source",
                "../edited",
            ],
            1,
            false,
        ),
        one("ps", ps.clone(), 0, false),
        one("cp", vec!["cp", "-c", "../source", "out"], 0, true),
        one("mkdir", vec!["mkdir", "out"], 0, true),
        one("rm", vec!["rm", "-f", "out"], 0, true),
        one("mkdir-many", mkdir, 0, true),
        one("rm-many", rm, 0, true),
        Case {
            name: "stage",
            steps: vec![
                vec!["mkdir", "out"],
                vec!["cp", "-c", "../source", "out/copy"],
                vec!["diff", "-q", "../source", "out/copy"],
                ps.clone(),
                vec!["rm", "-f", "out/copy"],
            ],
            status: 0,
            writes: true,
        },
        Case {
            name: "review",
            steps: vec![
                same,
                ps,
                vec!["head", "-n", "5", "../source"],
                vec!["tail", "-n", "5", "../source"],
                vec!["wc", "-l", "../source"],
                vec!["grep", "-Fn", "ITEM_070000", "../source"],
            ],
            status: 0,
            writes: false,
        },
    ];
    if cfg.only.iter().any(|n| !cases.iter().any(|c| c.name == n)) {
        return Err(io::Error::other("unknown agent case"));
    }
    let bins = plans::bins();
    let mut seed = Seed::new(173);
    writeln!(out, "{HEADER}")?;
    for case in cases.iter().filter(|c| cfg.selected(c.name)) {
        let mut variants = vec![
            ("BSD", case.plan(None, None)),
            ("JUtils", case.plan(Some(j), None)),
        ];
        if let Some(previous) = cfg.baseline.as_deref() {
            variants.push(("previous", case.plan(Some(previous), None)))
        }
        if case.steps.len() == 1 && case.name != "ps" {
            let tool = case.steps[0][0];
            for (label, prefix) in [("GNU", "g"), ("uutils", "uu-")] {
                if let Some(exe) = plans::which(&bins, &format!("{prefix}{tool}")) {
                    variants.push((label, case.plan(None, Some(&exe))));
                }
            }
        }
        // Compare equivalent output with individual tools chosen for this workload.
        if case.name == "review"
            && let Some(rg) = plans::which(&bins, "rg")
            && let Some(diff) = plans::which(&bins, "gdiff")
        {
            let mut mixed = case.plan(None, None);
            mixed[0] = diff;
            let i = mixed.iter().position(|s| s == "/usr/bin/grep").unwrap();
            mixed.splice(
                i..i + 1,
                [
                    rg,
                    "--no-config".into(),
                    "--color=never".into(),
                    "--no-heading".into(),
                    "--no-filename".into(),
                ],
            );
            variants.push(("mixed", mixed));
        }
        let mut first = Vec::new();
        let mut reference = None;
        for (label, plan) in &variants {
            first.push(case.time(dir, plan, 1, 1)?.1[0].0);
            let bytes = case.verify(dir, plan)?;
            if let Some(expected) = reference.as_ref()
                && expected != &bytes
            {
                return Err(io::Error::other(format!(
                    "{} {label} output mismatch: {:?}",
                    case.name,
                    String::from_utf8_lossy(&bytes[..bytes.len().min(200)])
                )));
            }
            reference = Some(bytes);
        }
        for &jobs in &cfg.jobs {
            let mut stats: Vec<_> = variants.iter().map(|_| Stats::default()).collect();
            let mut order: Vec<_> = (0..variants.len()).collect();
            for _ in 0..cfg.batches {
                seed.shuffle(&mut order);
                for &i in &order {
                    stats[i].add(case.time(dir, &variants[i].1, jobs, cfg.rounds(jobs))?)
                }
            }
            print!("{} {jobs}", case.name);
            for (i, (label, _)) in variants.iter().enumerate() {
                let s = &mut stats[i];
                writeln!(
                    out,
                    "{},{label},{jobs},{},{:.4},{}",
                    case.name,
                    s.samples.len(),
                    first[i],
                    s.summary()
                )?;
                print!(" {label}={:.1}", s.rate());
            }
            println!();
        }
    }
    Ok(())
}

#[test]
fn failed_comparisons_and_missing_mutations_are_detected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = Case {
        name: "mkdir",
        steps: vec![vec!["mkdir", "out"]],
        status: 0,
        writes: true,
    };
    let paths = case.prepare(root, 3).unwrap();
    assert_eq!(paths.len(), 3);
    assert!(case.check(&paths).is_err());
    let args = vec!["/usr/bin/true".to_string()];
    assert!(measure::sequence(&args, 1, "/dev/null", true, &|exe| command(exe, root)).is_err());
    let args = vec!["/usr/bin/false".to_string()];
    assert!(measure::sequence(&args, 0, "/dev/null", true, &|exe| command(exe, root)).is_err());
}
