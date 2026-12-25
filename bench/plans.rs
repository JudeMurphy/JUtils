use crate::{ROOT, Seed, Settings, cases::*, command, process::capture};
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

type Plan = Vec<String>;
type Variants = Vec<(&'static str, Plan)>;
type Matrix = Vec<(String, Variants)>;

fn argv(args: &[&str]) -> Plan {
    args.iter().map(|s| s.to_string()).collect()
}

pub fn stdin_file(name: &str) -> &'static str {
    match name {
        "tr" | "tr-upper" | "delete" => "code",
        "large-tr" => "large",
        "strip-cr" => "crlf",
        _ => "/dev/null",
    }
}

fn fixture(dir: &Path, cases: &Matrix, excerpts: bool, fresh: bool) -> io::Result<()> {
    use std::fmt::Write as _;
    let needs = |arg: &str| {
        cases.iter().any(|(name, variants)| {
            stdin_file(name) == arg
                || variants
                    .iter()
                    .any(|(_, plan)| plan.iter().any(|v| v == arg))
        })
    };
    let git = cases
        .iter()
        .any(|(name, _)| name.starts_with("git-") || name == "sequence");
    if git || needs("tree") {
        fs::create_dir(dir.join("tree"))?;
        for i in 0..512 {
            let file = File::create(dir.join(format!("tree/file{i:03}.rs")))?;
            if git && !fresh {
                // Keep unchanged files outside Git's same-second index check.
                file.set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600),
                )?;
            }
        }
    }
    if needs("code.link") {
        std::os::unix::fs::symlink("code", dir.join("code.link"))?;
    }
    if needs("project") {
        for i in 0..128 {
            let root = dir.join(format!("project/workspace_{}/crate{i:03}", i % 16));
            fs::create_dir_all(&root)?;
            for k in 0..128 {
                let name = if k == 1 {
                    "Cargo.toml".to_owned()
                } else {
                    let ext = if k % 4 == 0 { "rs" } else { "txt" };
                    format!("module{k:03}.{ext}")
                };
                File::create(root.join(name))?;
            }
        }
    }
    if needs("wide") {
        fs::create_dir(dir.join("wide"))?;
        for i in 0..8192 {
            File::create(dir.join(format!("wide/module_{i}.rs")))?;
        }
    }
    if git || needs("empty") {
        File::create(dir.join("empty"))?;
    }
    if git || needs("lines") {
        fs::write(dir.join("lines"), vec![b'\n'; 10_000_000])?;
    }
    if needs("dense-log") {
        let mut file = File::create(dir.join("dense-log"))?;
        let block = vec![b'\n'; 1 << 20];
        for _ in 0..40 {
            file.write_all(&block)?;
        }
    }
    for (name, run, stride) in [("paths", 256, 1), ("cycling", 1, 17), ("shuffled", 1, 17)] {
        if !needs(name) {
            continue;
        }
        let rows: Vec<_> = (0..512).map(|i| format!("src/module_{i}.rs\n")).collect();
        let mut file = io::BufWriter::with_capacity(128 << 10, File::create(dir.join(name))?);
        // Use the same multiset as cycling, with a deterministic random order.
        let mut keys: Vec<_> = (0..1_200_000)
            .map(|i| (i / run * stride % rows.len()) as u16)
            .collect();
        if name == "shuffled" {
            Seed::new(918).shuffle(&mut keys);
        }
        for key in keys {
            file.write_all(rows[key as usize].as_bytes())?;
        }
        file.flush()?;
    }
    if needs("diagnostics") {
        let mut block = String::new();
        for i in 0..8192 {
            if i % 257 == 0 {
                writeln!(
                    block,
                    "src/parser.rs:{i}: error: invalid call in {}",
                    "module::".repeat(28)
                )
                .unwrap();
            } else if i % 37 == 0 {
                block.push('\n');
            } else if i % 11 == 0 {
                writeln!(block, "src/lexer.rs:{i}: unexpected token λ").unwrap();
            } else {
                writeln!(block, "ok tests/module_{i}").unwrap();
            }
        }
        let mut file = File::create(dir.join("diagnostics"))?;
        for _ in 0..128 {
            file.write_all(block.as_bytes())?;
        }
    }
    let code_file =
        git || excerpts || needs("code.link") || needs("code") || needs("crlf") || needs("large");
    if !code_file && !needs("logs") {
        return Ok(());
    }
    let mut code = String::with_capacity(1835027);
    let mut rng = Seed::new(71);
    for i in 0..16384 {
        let start = code.len();
        let kind = if i % 127 == 0 { "needle" } else { "source" };
        writeln!(
            code,
            "{kind} module_{:05}:pub fn read_{i:05}() -> usize {{ 42 }}",
            rng.below(20000)
        )
        .unwrap();
        code.extend_from_within(start..);
    }
    if git || needs("large") {
        let mut f = File::create(dir.join("large"))?;
        for _ in 0..16 {
            f.write_all(code.as_bytes())?;
        }
    }
    if needs("logs") {
        let mut logs = File::create(dir.join("logs"))?;
        for _ in 0..64 {
            logs.write_all(code.as_bytes())?;
        }
        if !code_file {
            return Ok(());
        }
    }
    if git {
        fs::write(dir.join("code"), &code)?;
        for args in [
            &["init", "-q"][..],
            &["add", "code", "tree"],
            &[
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "user.name=test",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            if !command("git", dir).args(args).status()?.success() {
                return Err(io::Error::other(format!("git {args:?} failed")));
            }
        }
    }
    code.push_str("changed module:end\n");
    fs::write(dir.join("code"), &code)?;
    if needs("crlf") {
        fs::write(dir.join("crlf"), code.replace("\n", "\r\n"))?;
    }
    Ok(())
}

pub fn bins() -> Vec<PathBuf> {
    let mut paths = vec![];
    for formula in fs::read_dir(Path::new(ROOT).join("target/competitors"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for version in fs::read_dir(formula.path()).into_iter().flatten().flatten() {
            paths.push(version.path().join("bin"));
        }
    }
    paths
}
pub fn which(bins: &[PathBuf], name: &str) -> Option<String> {
    let executable = |p: &PathBuf| {
        p.is_file()
            && p.metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    };
    let mut local = bins.iter().map(|p| p.join(name)).filter(executable);
    if let Some(path) = local.next()
        && local.next().is_none()
    {
        return path.into_os_string().into_string().ok();
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|p| p.join(name))
        .find(executable)?
        .into_os_string()
        .into_string()
        .ok()
}

fn utilities(suite: &str, cases: Cases, j: &str) -> Matrix {
    let bins = bins();
    let mut result: Matrix = vec![];
    for &(name, cmd) in cases {
        let original = argv(cmd);
        if let ["pipe", upstream, flag, path, "::", "sed", "-n", script] = cmd {
            let mut variants = vec![("JUtils", [argv(&[j]), original].concat())];
            let source = if *upstream == "cat" {
                "/bin/cat"
            } else {
                "/usr/bin/nl"
            };
            variants.push((
                "BSD",
                argv(&[source, flag, path, "|", "/usr/bin/sed", "-n", script]),
            ));
            if let (Some(tool), Some(sed)) =
                (which(&bins, &format!("g{upstream}")), which(&bins, "gsed"))
            {
                variants.push(("GNU", argv(&[&tool, flag, path, "|", &sed, "-n", script])));
            }
            result.push((name.into(), variants));
            continue;
        }
        let cmd = cmd.strip_prefix(&["batch"]).unwrap_or(cmd);
        let tool = if cmd[0] == "rg" { "grep" } else { cmd[0] };
        let root = if matches!(tool, "ls" | "cat" | "pwd" | "realpath") {
            "/bin"
        } else {
            "/usr/bin"
        };
        let mut bsd = argv(cmd);
        bsd[0] = format!("{root}/{tool}");
        let mut variants = vec![("BSD", bsd), ("JUtils", [argv(&[j]), original].concat())];
        // GNU and uutils pad the count to a different width than BSD uniq.
        if suite != "--extra" && !cmd.starts_with(&["uniq", "-c"]) {
            if tool != "wc" {
                for (label, prefix) in [("GNU", "g"), ("uutils", "uu-")] {
                    if let Some(path) = which(&bins, &format!("{prefix}{tool}")) {
                        let args = if name == "stat" {
                            argv(&["-c", "%s", "code"])
                        } else {
                            argv(&cmd[1..])
                        };
                        variants.push((label, [vec![path], args].concat()));
                    }
                }
            }
            if tool == "grep"
                && let Some(rg) = which(&bins, "rg")
            {
                let mut plan = argv(&[
                    &rg,
                    "--no-config",
                    "--no-heading",
                    "--no-filename",
                    "--color=never",
                ]);
                plan.extend(argv(&cmd[1..]));
                variants.push(("rg", plan));
            }
            if tool == "find"
                && let Some(fd) = which(&bins, "fd")
            {
                let mut plan = argv(&[
                    &fd,
                    "-j1",
                    "--hidden",
                    "--no-ignore",
                    "--color",
                    "never",
                    "--type",
                    "f",
                ]);
                if suite == "--traversal" {
                    let pattern = if name == "find-manifest" {
                        r"^Cargo\.toml$"
                    } else {
                        r"\.rs$"
                    };
                    plan.extend(argv(&["--case-sensitive", pattern, cmd[1]]));
                } else {
                    plan.extend(argv(&["--max-depth", "1", ".", cmd[1]]));
                }
                variants.push(("fd", plan));
            }
        }
        result.push((name.into(), variants));
    }
    if suite == "--traversal" {
        let mut variants = vec![];
        for label in ["BSD", "GNU", "uutils", "JUtils"] {
            let batch = label == "JUtils";
            let mut plan = if batch { argv(&[j, "batch"]) } else { vec![] };
            let mut stages = 0;
            for (name, choices) in &result {
                if !matches!(
                    name.as_str(),
                    "pwd" | "realpath" | "readlink" | "stat" | "dirname" | "basename"
                ) {
                    continue;
                }
                let Some((_, args)) = choices.iter().find(|(key, _)| *key == label) else {
                    break;
                };
                if stages > 0 {
                    plan.push(if batch { ":::".into() } else { ";".into() });
                }
                plan.extend_from_slice(&args[usize::from(batch)..]);
                stages += 1;
            }
            if stages == 6 {
                variants.push((label, plan));
            }
        }
        result.push(("inspect".into(), variants));
    }
    result
}

fn standard(j: &str) -> Matrix {
    const APPLE: &str = "/usr/bin/git";
    const XCODE: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/git";
    let xcode = Path::new(XCODE).is_file();
    let git = which(&[], "git").unwrap_or_else(|| "git".into());
    let mut m = vec![(
        "startup".into(),
        vec![
            ("BSD", argv(&["/bin/cat", "empty"])),
            ("JUtils", argv(&[j, "cat", "empty"])),
        ],
    )];
    m.extend(utilities("", COMMANDS, j));
    m.push((
        "pipeline".into(),
        vec![
            (
                "BSD",
                argv(&[
                    "/bin/cat",
                    "code",
                    "|",
                    "/usr/bin/grep",
                    "-aF",
                    "needle",
                    "|",
                    "/usr/bin/wc",
                    "-l",
                ]),
            ),
            (
                "JUtils",
                argv(&[
                    j, "pipe", "cat", "code", "::", "grep", "-aF", "needle", "::", "wc", "-l",
                ]),
            ),
        ],
    ));
    for &(name, cmd) in READS {
        let with = |prefix: &[&str]| [argv(prefix), argv(cmd)].concat();
        let mut variants = vec![
            ("Apple", with(&[APPLE])),
            ("JUtils", with(&[j, "apple-git"])),
            ("PATH", with(&[&git])),
            ("pass", with(&[j, "git"])),
        ];
        if xcode {
            variants.push(("Xcode", with(&[XCODE])));
        }
        m.push((format!("git-{name}"), variants));
    }
    let lookup = |case: &str, label: &str| -> &Plan {
        &m.iter()
            .find(|(n, _)| n == case)
            .unwrap()
            .1
            .iter()
            .find(|(k, _)| *k == label)
            .unwrap()
            .1
    };
    let mut files = vec![];
    for label in ["BSD", "JUtils", "batch"] {
        let batch = label == "batch";
        let mut plan = if batch { argv(&[j, "batch"]) } else { vec![] };
        for (i, case) in ["grep", "head", "sed", "cut", "tail", "find", "pipeline"]
            .iter()
            .enumerate()
        {
            if i > 0 {
                plan.push(if batch { ":::".into() } else { ";".into() });
            }
            let args = lookup(case, if batch { "JUtils" } else { label });
            plan.extend_from_slice(&args[usize::from(batch)..]);
        }
        files.push((label, plan));
    }
    let mut sequence = vec![];
    for (label, git, i) in [
        ("BSD", "Apple", 0),
        ("direct", if xcode { "Xcode" } else { "Apple" }, 0),
        ("JUtils", "JUtils", 1),
        ("batch", "JUtils", 2),
    ] {
        let mut plan = vec![];
        for case in ["git-status", "git-diff"] {
            plan.extend_from_slice(lookup(case, git));
            plan.push(";".into());
        }
        plan.extend_from_slice(&files[i].1);
        sequence.push((label, plan));
    }
    m.push(("files".into(), files));
    m.push(("sequence".into(), sequence));
    m
}

pub fn matrix(cfg: &Settings, dir: &Path, j: &str) -> io::Result<Matrix> {
    let suite = cfg.suite.as_str();
    let mut m = if suite.is_empty() || suite == "--fresh-index" {
        standard(j)
    } else {
        let cases = match suite {
            "--extra" => EXTRA,
            "--counters" => COUNTERS,
            "--selectors" => SELECTORS,
            "--excerpts" => EXCERPTS,
            "--lookups" => LOOKUPS,
            "--lengths" => LENGTHS,
            "--traversal" => TRAVERSAL,
            "--filters" => FILTERS,
            "--large" => LARGE,
            "--scans" => SCANS,
            "--words" => WORDS,
            "--slices" => SLICES,
            "--records" => RECORDS,
            _ => unreachable!(),
        };
        utilities(suite, cases, j)
    };
    // A workflow run also checks each constituent command in isolation.
    if !cfg.only.iter().any(|case| case == "sequence") {
        m.retain(|(name, _)| cfg.selected(name));
    }
    let excerpts =
        suite == "--counters" && (cfg.selected("head-batch") || cfg.selected("tail-batch"));
    fixture(dir, &m, excerpts, suite == "--fresh-index")?;
    if excerpts {
        let code = fs::read(dir.join("code"))?;
        let paths: Vec<_> = (0..64).map(|i| format!("part-{i}")).collect();
        for (i, path) in paths.iter().enumerate() {
            let start = i * 112;
            fs::write(dir.join(path), &code[start..start + 256 * 1024])?;
        }
        for tool in ["head", "tail"] {
            let name = format!("{tool}-batch");
            if !cfg.selected(&name) {
                continue;
            }
            let mut batch = argv(&[j, "batch"]);
            let mut expected = vec![];
            for path in &paths {
                if batch.len() > 2 {
                    batch.push(":::".into());
                }
                batch.extend(argv(&[tool, path]));
                expected.extend(verify(
                    &argv(&[&format!("/usr/bin/{tool}"), path]),
                    dir,
                    "/dev/null",
                )?);
            }
            if verify(&batch, dir, "/dev/null")? != expected {
                return Err(io::Error::other(format!("{tool} batch differs from BSD")));
            }
            m.push((name, vec![("JUtils", batch)]));
        }
    }
    for name in &cfg.only {
        if !m.iter().any(|(n, _)| n == name) {
            return Err(io::Error::other(format!("unknown case: {name}")));
        }
    }
    if let Some(old) = &cfg.baseline {
        for (_, variants) in &mut m {
            for (label, previous) in [
                ("JUtils", "previous"),
                ("batch", "previous-batch"),
                ("pass", "previous-pass"),
            ] {
                if let Some((_, plan)) = variants.iter().find(|(k, _)| *k == label) {
                    variants.push((
                        previous,
                        plan.iter()
                            .map(|a| if a == j { old.clone() } else { a.clone() })
                            .collect(),
                    ));
                }
            }
        }
    }
    Ok(m)
}

// Check every stage, including stderr and failures masked by a downstream count.
pub fn verify(plan: &[String], dir: &Path, input: &str) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    for step in plan.split(|s| s == ";") {
        let mut children =
            crate::measure::pipeline(step, input, true, true, &|exe| command(exe, dir))?;
        if children.len() == 1 {
            let mut result = checked(children.pop().unwrap(), step)?;
            if output.is_empty() {
                output = result;
            } else {
                output.append(&mut result);
            }
            continue;
        }
        // Drain all streams in parallel, including diagnostics from upstream.
        std::thread::scope(|s| -> io::Result<()> {
            let handles: Vec<_> = children
                .into_iter()
                .map(|p| s.spawn(move || checked(p, step)))
                .collect();
            for h in handles {
                output.extend(h.join().unwrap()?);
            }
            Ok(())
        })?;
    }
    Ok(output)
}

fn checked(p: std::process::Child, step: &[String]) -> io::Result<Vec<u8>> {
    let result = capture(p, 30)?;
    if !result.status.success() || !result.stderr.is_empty() {
        return Err(io::Error::other(format!(
            "{step:?} exited {}: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    Ok(result.stdout)
}

#[test]
fn failures_reach_the_caller() {
    let dir = Path::new(ROOT);
    for plan in [
        &["/usr/bin/false", "|", "/usr/bin/true"],
        &["/bin/cat", "|", "/no-such-stage"],
    ] {
        assert!(verify(&argv(plan), dir, "/dev/null").is_err());
    }
    assert!(verify(&argv(&["/bin/echo"]), dir, "/no-such-file").is_err());
}

#[test]
fn git_fixture_has_one_change_and_stable_tracked_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = Settings::parse(["--only", "git-status"].into_iter().map(String::from)).unwrap();
    matrix(&cfg, root, "jutils").unwrap();
    let index = root
        .join(".git/index")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    for entry in fs::read_dir(root.join("tree")).unwrap() {
        let modified = entry.unwrap().metadata().unwrap().modified().unwrap();
        assert!(index.duration_since(modified).unwrap().as_secs() > 0);
    }
    let status = verify(&argv(&["git", "status", "--porcelain"]), root, "/dev/null").unwrap();
    assert_eq!(status, b" M code\n?? empty\n?? large\n?? lines\n");
}

#[test]
fn standalone_filter_creates_stdin_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["--filters", "--only", "strip-cr"];
    let cfg = Settings::parse(args.into_iter().map(String::from)).unwrap();
    let plans = matrix(&cfg, dir.path(), "jutils").unwrap();
    let input = fs::read(dir.path().join(stdin_file(&plans[0].0))).unwrap();
    assert!(input.ends_with(b"changed module:end\r\n"));
}

#[test]
fn dense_counter_only_creates_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["--counters", "--only", "sed-dense-log"];
    let cfg = Settings::parse(args.into_iter().map(String::from)).unwrap();
    let plans = matrix(&cfg, dir.path(), "jutils").unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    let file = dir.path().join("dense-log");
    assert_eq!(file.metadata().unwrap().len(), 40 << 20);
    let count = verify(
        &argv(&["/usr/bin/wc", "-l"]),
        dir.path(),
        file.to_str().unwrap(),
    )
    .unwrap();
    assert_eq!(String::from_utf8(count).unwrap().trim(), "41943040");
}

#[test]
fn inspection_batch_is_six_ordered_reads() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Settings::parse(
        ["--traversal", "--only", "inspect"]
            .into_iter()
            .map(String::from),
    )
    .unwrap();
    let plans = matrix(&cfg, dir.path(), "jutils").unwrap();
    assert_eq!(plans.len(), 1);
    let steps = |label| &plans[0].1.iter().find(|(k, _)| *k == label).unwrap().1;
    assert_eq!(steps("BSD").split(|s| s == ";").count(), 6);
    assert_eq!(steps("JUtils").split(|s| s == ":::").count(), 6);
    assert!(dir.path().join("code.link").is_file());
    assert_eq!(
        verify(steps("BSD"), dir.path(), "/dev/null")
            .unwrap()
            .split(|&b| b == b'\n')
            .count(),
        7
    );
}

#[test]
fn diagnostics_have_sparse_overlong_records() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Settings::parse(["--lengths"].into_iter().map(String::from)).unwrap();
    let plans = matrix(&cfg, dir.path(), "jutils").unwrap();
    assert_eq!(plans.len(), LENGTHS.len());
    let text = fs::read_to_string(dir.path().join("diagnostics")).unwrap();
    assert_eq!(text.lines().count(), 1_048_576);
    assert_eq!(text.lines().filter(|line| line.len() > 120).count(), 4096);
}

#[test]
fn selector_path_fixtures_match_original_inputs() {
    for (name, digest) in [
        (
            "paths",
            "5e1552dd2d61d2cf8a600a5748ac62654f0ced5cf59e96bc7398878d0127b8b8",
        ),
        (
            "cycling",
            "f90733806f9260a2497d2a5f36b841581fe685778e6c839fc520f0a9461f1ae9",
        ),
        (
            "shuffled",
            "45513e4305d987779089a221365698cda1d21a0cd2cc13351eee4820d1ff8c45",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let args = ["--selectors", "--only", &format!("sort-{name}")];
        let cfg = Settings::parse(args.into_iter().map(String::from)).unwrap();
        let plans = matrix(&cfg, dir.path(), "jutils").unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        let hash = verify(
            &argv(&["/usr/bin/shasum", "-a", "256", name]),
            dir.path(),
            "/dev/null",
        )
        .unwrap();
        assert_eq!(hash, format!("{digest}  {name}\n").as_bytes());
    }
}

#[test]
fn seeded_inputs_match_published_workloads() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        dir.path(),
        &utilities("--large", LARGE, "jutils"),
        false,
        false,
    )
    .unwrap();
    let digests = command("/usr/bin/shasum", dir.path())
        .args(["-a", "256", "code", "large"])
        .output()
        .unwrap();
    assert!(digests.status.success());
    assert_eq!(
        String::from_utf8(digests.stdout).unwrap(),
        "5f0d421d924dc20976884951ec086f7915eda59a9beb021961d731d679181387  code\na3ba5cd27bd63fb9d2fcdc0f0e788bfd7210f8aae4a3db48c52379ba762f1f84  large\n"
    );
}
