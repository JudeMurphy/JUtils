//! Compare complete replies on independent private connections against fresh tools.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::Barrier,
    thread,
    time::Instant,
};

struct Plan {
    name: &'static str,
    commands: Vec<Vec<String>>,
    input: Vec<u8>,
    session: bool,
}

fn plan(name: &'static str, args: Vec<Vec<&str>>) -> Plan {
    Plan {
        name,
        commands: args
            .into_iter()
            .map(|a| a.into_iter().map(str::to_owned).collect())
            .collect(),
        input: vec![],
        session: false,
    }
}

fn worker(bin: &str, git: &str, reads: &[Vec<&str>]) -> Plan {
    let mut spec = plan("worker", vec![vec![bin]]);
    if reads.iter().any(|row| row[0] == "git") {
        spec.commands[0].extend(["--git".to_owned(), git.to_owned()]);
    }
    spec.input = format!("{}\n", json!({"id":1,"reads":reads})).into_bytes();
    spec.session = true;
    spec
}

fn setup(
    root: &Path,
    cli: &str,
    agent: &str,
    rg: &str,
    git: &str,
) -> Vec<(&'static str, Vec<Plan>)> {
    fs::create_dir(root.join("src")).unwrap();
    let mut paths = vec![];
    let mut keys = vec![];
    for i in 0..128 {
        let path = format!("src/item_{i:03}.rs");
        let key = format!("entry_{i:03}");
        let text = format!(
            "pub fn {key}() {{}}\n{}",
            "// source fixture for an agent file review\n".repeat(96)
        );
        fs::write(root.join(&path), text).unwrap();
        paths.push(path);
        keys.push(key);
    }
    for args in [
        vec!["init", "-q"],
        vec!["add", "src"],
        vec![
            "-c",
            "user.name=Local",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "start",
        ],
    ] {
        assert!(
            command(root, &[git.to_owned()])
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::write(
        root.join("src/item_127.rs"),
        "pub fn entry_127() { /* changed */ }\n",
    )
    .unwrap();
    if env::var("CORE_ONLY").as_deref() == Ok("1") {
        fs::write(
            root.join("src/test_checkout.rs"),
            "#[test]\nfn test_checkout() { entry_000(); entry_127(); }\n",
        )
        .unwrap();
        keys.extend((0..128).map(|i| format!("missing_{i:03}")));
        let mut flags = vec![
            rg,
            "--no-config",
            "--no-heading",
            "--color=never",
            "--no-ignore",
            "--hidden",
            "--sort",
            "path",
            "-nFH",
        ];
        let mut cli_search = vec![cli, "search-many", "--root", "src", "--"];
        let mut search = vec!["index", "many", "src"];
        for key in &keys {
            flags.extend(["-e", key]);
            cli_search.push(key);
            search.push(key);
        }
        flags.push("src");
        let lookups: Vec<_> = keys
            .iter()
            .take(8)
            .map(|key| vec!["understand", "src", key.as_str()])
            .collect();
        let mut separate = worker(agent, git, &lookups);
        separate.name = "separate";
        separate.input = lookups
            .iter()
            .flat_map(|q| worker(agent, git, std::slice::from_ref(q)).input)
            .collect();
        let cli_lookups = lookups
            .iter()
            .map(|q| vec![cli, "understand", "--root", "src", q[2]])
            .collect();
        return vec![
            (
                "context8",
                vec![
                    plan("reference", cli_lookups),
                    separate,
                    worker(agent, git, &lookups),
                ],
            ),
            (
                "many",
                vec![
                    plan("rg", vec![flags]),
                    plan("cli", vec![cli_search]),
                    worker(agent, git, &[search]),
                ],
            ),
            (
                "understand",
                vec![
                    plan(
                        "cli",
                        vec![vec![cli, "understand", "--root", "src", "entry_000"]],
                    ),
                    worker(agent, git, &[vec!["understand", "src", "entry_000"]]),
                ],
            ),
            (
                "impact",
                vec![
                    plan(
                        "cli",
                        vec![vec![cli, "impact", "--git", git, "--root", "src"]],
                    ),
                    worker(agent, git, &[vec!["git", "impact", "src"]]),
                ],
            ),
        ];
    }
    let path = paths[0].as_str();
    let simple = vec![
        vec!["head", "-n", "3", path],
        vec!["wc", "-l", path],
        vec!["grep", "-Fn", "entry_", path],
        vec!["tail", "-n", "2", path],
        vec!["sed", "-n", "4,6p", path],
    ];
    let mut argv = vec![cli, "batch"];
    for read in &simple {
        if argv.len() > 2 {
            argv.push(":::");
        }
        argv.extend(read);
    }
    let mut native = simple.clone();
    for item in &mut native {
        item[0] = match item[0] {
            "head" => "/usr/bin/head",
            "wc" => "/usr/bin/wc",
            "grep" => "/usr/bin/grep",
            "tail" => "/usr/bin/tail",
            "sed" => "/usr/bin/sed",
            _ => unreachable!(),
        };
    }
    let mut tasks = vec![
        (
            "preview",
            vec![
                plan("macOS", vec![native[0].clone()]),
                plan("cli", vec![vec![cli, "head", "-n", "3", path]]),
                worker(agent, git, &simple[..1]),
            ],
        ),
        (
            "review",
            vec![
                plan("macOS", native.clone()),
                plan("batch", vec![argv]),
                worker(agent, git, &simple),
            ],
        ),
        (
            "files",
            vec![
                plan(
                    "rg",
                    vec![vec![
                        rg,
                        "--no-config",
                        "--files",
                        "--no-ignore",
                        "--hidden",
                        "--sort",
                        "path",
                        "src",
                    ]],
                ),
                worker(agent, git, &[vec!["index", "files", "src"]]),
            ],
        ),
    ];
    for (name, n) in [("search", 1), ("symbols", 8)] {
        let mut flags = vec![
            rg,
            "--no-config",
            "--no-heading",
            "--color=never",
            "--no-ignore",
            "--hidden",
            "--sort",
            "path",
            "-nFH",
        ];
        let mut reads = vec![];
        for key in keys.iter().take(n) {
            flags.extend(["-e", key]);
            reads.push(vec!["index", "lines", "src", key]);
        }
        flags.push("src");
        tasks.push((
            name,
            vec![plan("rg", vec![flags]), worker(agent, git, &reads)],
        ));
    }
    let mut sizes = plan("git-batch", vec![vec![git, "cat-file", "--batch-check"]]);
    let objects: Vec<_> = paths
        .iter()
        .take(8)
        .map(|path| format!("HEAD:{path}"))
        .collect();
    let mut read = vec!["git", "sizes"];
    for object in &objects {
        writeln!(&mut sizes.input, "{object}").unwrap();
        read.push(object);
    }
    tasks.push(("objects", vec![sizes, worker(agent, git, &[read])]));
    let mut review = simple.clone();
    review.extend([vec!["git", "status"], vec!["git", "diff"]]);
    native.extend([
        vec![
            git,
            "--no-pager",
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--no-renames",
            "--untracked-files=all",
            "-z",
        ],
        vec![
            git,
            "--no-pager",
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--",
        ],
    ]);
    tasks.push((
        "checkout",
        vec![plan("macOS-git", native), worker(agent, git, &review)],
    ));
    tasks
}

fn command(root: &Path, argv: &[String]) -> Command {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1");
    cmd
}

#[derive(Default)]
struct Usage {
    cpu: f64,
    peak: i64,
}
impl Usage {
    fn wait(&mut self, child: Child) {
        let mut status = 0;
        // SAFETY: wait for this child only and read rusage after success.
        unsafe {
            let mut usage = std::mem::zeroed();
            while libc::wait4(child.id() as _, &mut status, 0, &mut usage) < 0 {
                assert_eq!(
                    io::Error::last_os_error().kind(),
                    io::ErrorKind::Interrupted
                );
            }
            assert!(
                ExitStatus::from_raw(status).success(),
                "child failed: {status}"
            );
            for t in [usage.ru_utime, usage.ru_stime] {
                self.cpu += t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
            }
            self.peak = self.peak.max(usage.ru_maxrss);
        }
    }
}

fn launch(root: &Path, args: &[String], input: bool) -> Child {
    command(root, args)
        .stdin(if input { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn native(root: &Path, plan: &Plan, usage: &mut Usage) -> Vec<u8> {
    let mut out = vec![];
    for args in &plan.commands {
        let mut child = launch(root, args, !plan.input.is_empty());
        if let Some(mut input) = child.stdin.take() {
            input.write_all(&plan.input).unwrap();
        }
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        usage.wait(child);
    }
    out
}

fn query(child: &mut Child, rx: &mut impl BufRead, req: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    for line in req.split_inclusive(|b| *b == b'\n') {
        child.stdin.as_mut().unwrap().write_all(line).unwrap();
        let mut answer = vec![];
        rx.read_until(b'\n', &mut answer).unwrap();
        let reply: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(reply["id"], 1);
        for entry in reply["results"].as_array().unwrap() {
            assert_eq!(entry["status"], 0, "{entry}");
            if let Some(context) = entry.get("context") {
                serde_json::to_writer(&mut out, context).unwrap();
                out.push(b'\n');
            } else {
                out.extend_from_slice(entry["out"].as_str().unwrap().as_bytes());
            }
        }
    }
    out
}

struct Batch {
    start: Instant,
    first: Instant,
    end: Instant,
    done: Instant,
    usage: Usage,
    warm: Vec<f64>,
}

fn lane(root: &Path, plan: &Plan, reference: &[u8], loops: usize, gate: &Barrier) -> Batch {
    let mut usage = Usage::default();
    let mut warm = Vec::with_capacity(loops);
    gate.wait();
    let start = Instant::now();
    let mut session = plan.session.then(|| {
        let mut c = launch(root, &plan.commands[0], true);
        let reader = BufReader::new(c.stdout.take().unwrap());
        (c, reader)
    });
    let mut run = || {
        let data = match session.as_mut() {
            Some((c, r)) => query(c, r, &plan.input),
            None => native(root, plan, &mut usage),
        };
        if data != reference {
            // A retained session reports how many files needed a new parse.
            let context = |bytes: &[u8]| {
                serde_json::Deserializer::from_slice(bytes)
                    .into_iter::<Value>()
                    .map(|row| {
                        let mut value = row.unwrap();
                        assert!(value["index"]["parsed"].is_u64());
                        value["index"]["parsed"] = Value::Null;
                        value
                    })
                    .collect::<Vec<_>>()
            };
            assert!(
                plan.session && data.starts_with(b"{"),
                "output mismatch: {}",
                plan.name
            );
            assert_eq!(context(&data), context(reference));
        }
    };
    run();
    let first = Instant::now();
    for _ in 0..loops {
        let t = Instant::now();
        run();
        warm.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let end = Instant::now();
    if let Some((mut c, _)) = session {
        drop(c.stdin.take());
        usage.wait(c);
    }
    Batch {
        start,
        first,
        end,
        done: Instant::now(),
        usage,
        warm,
    }
}

fn quantile(values: &mut [f64], p: usize) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    values[(values.len() * p).div_ceil(100) - 1]
}

fn main() {
    let path = |var: &str, default: &str| -> PathBuf {
        fs::canonicalize(env::var(var).unwrap_or_else(|_| default.to_owned())).unwrap()
    };
    let cli = path("JUTILS", "dist/jutils");
    let agent = path("JUTILS_AGENT", "dist/jutils-agent");
    let rg = path("RG", "/opt/homebrew/bin/rg");
    let git = path("GIT_BIN", "/usr/bin/git");
    let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR").to_owned() + "/target").unwrap();
    let root = tmp.path();
    let tasks = setup(
        root,
        cli.to_str().unwrap(),
        agent.to_str().unwrap(),
        rg.to_str().unwrap(),
        git.to_str().unwrap(),
    );
    let widths: Vec<usize> = env::args().skip(1).map(|s| s.parse().unwrap()).collect();
    let repeats: usize = env::var("REPEATS")
        .unwrap_or_else(|_| "3".into())
        .parse()
        .unwrap();
    assert!(repeats > 0);
    println!(
        "case,route,jobs,repeats,requests,wall_s,first_p50_ms,first_p95_ms,warm_p50_ms,warm_p95_ms,per_sec,cpu_ms_per_request,busy_cores,peak_mib"
    );
    for (case, plans) in tasks {
        if env::var("SESSION_CASE").is_ok_and(|name| name != case) {
            continue;
        }
        let reference = native(root, &plans[0], &mut Usage::default());
        assert!(!reference.is_empty());
        let plans = &plans[usize::from(plans[0].name == "reference")..];
        for plan in plans {
            lane(root, plan, &reference, 1, &Barrier::new(1));
        }
        for &n in &widths {
            assert!((1..=100).contains(&n));
            let rounds = 3.max(12_usize.div_ceil(n));
            let mut totals: Vec<Vec<Vec<Batch>>> = plans.iter().map(|_| vec![]).collect();
            for i in 0..repeats {
                for j in 0..plans.len() {
                    let k = (i + j) % plans.len();
                    let gate = Barrier::new(n);
                    let run = || lane(root, &plans[k], &reference, rounds, &gate);
                    totals[k].push(thread::scope(|s| {
                        let threads: Vec<_> = (0..n).map(|_| s.spawn(run)).collect();
                        threads.into_iter().map(|h| h.join().unwrap()).collect()
                    }));
                }
            }
            for (plan, batches) in plans.iter().zip(totals) {
                let mut warm = vec![];
                let mut first = vec![];
                let (mut wall, mut cpu, mut peak) = (0., 0., 0);
                for batch in batches {
                    let start = batch.iter().map(|b| b.start).min().unwrap();
                    let end = batch.iter().map(|b| b.done).max().unwrap();
                    wall += (end - start).as_secs_f64();
                    for b in batch {
                        assert!(b.end >= b.first);
                        cpu += b.usage.cpu;
                        peak = peak.max(b.usage.peak);
                        first.push((b.first - b.start).as_secs_f64() * 1e3);
                        warm.extend(b.warm);
                    }
                }
                let count = first.len() + warm.len();
                println!(
                    "{case},{},{n},{repeats},{count},{wall:.6},{:.5},{:.5},{:.5},{:.5},{:.3},{:.5},{:.4},{:.3}",
                    plan.name,
                    quantile(&mut first, 50),
                    quantile(&mut first, 95),
                    quantile(&mut warm, 50),
                    quantile(&mut warm, 95),
                    count as f64 / wall,
                    cpu * 1000. / count as f64,
                    cpu / wall,
                    peak as f64 / 1048576.
                );
            }
        }
    }
}
