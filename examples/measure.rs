//! Time independent command sequences. No shell, persistent workers or caches in JUtils.
use std::{
    env,
    fs::File,
    process::{Command, Stdio},
    sync::Barrier,
    thread,
    time::Instant,
};

fn sequence(plan: &[String], input: &str, drain: bool) -> (f64, f64, i64) {
    let mut cpu = 0.;
    let mut rss = 0;
    let start = Instant::now();
    for step in plan.split(|s| s == ";") {
        let mut prev = None;
        let mut children = vec![];
        let mut stages = step.split(|s| s == "|").peekable();
        while let Some(argv) = stages.next() {
            let stdin = prev
                .take()
                .map(Stdio::from)
                .unwrap_or_else(|| File::open(input).unwrap().into());
            let stdout = if drain || stages.peek().is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            };
            let mut p = Command::new(&argv[0])
                .args(&argv[1..])
                .stdin(stdin)
                .stdout(stdout)
                .spawn()
                .unwrap();
            prev = p.stdout.take();
            children.push(p);
        }
        // A null destination lets some programs stop after a single match.
        // Draining before wait4 also avoids filling the pipe on larger outputs.
        if let Some(mut output) = prev {
            std::io::copy(&mut output, &mut std::io::sink()).unwrap();
        }
        for p in children {
            let mut status = 0;
            // wait4 returns resource use for this child only, even under concurrent load.
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            let pid = p.id() as libc::pid_t;
            assert_eq!(unsafe { libc::wait4(pid, &mut status, 0, &mut usage) }, pid);
            assert_eq!(status, 0, "failed {step:?}");
            for t in [usage.ru_utime, usage.ru_stime] {
                cpu += t.tv_sec as f64 * 1000. + t.tv_usec as f64 / 1000.;
            }
            rss = rss.max(usage.ru_maxrss);
        }
    }
    (start.elapsed().as_secs_f64() * 1000., cpu, rss)
}

fn main() {
    let args: Vec<_> = env::args().collect();
    let jobs: usize = args[1].parse().unwrap();
    let rounds: usize = args[2].parse().unwrap();
    let drain = args[4] == "--drain";
    let plan = &args[4 + usize::from(drain)..];
    let gate = Barrier::new(jobs);
    thread::scope(|scope| {
        let handles: Vec<_> = (0..jobs)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    let start = Instant::now();
                    let samples: Vec<_> = (0..rounds)
                        .map(|_| sequence(plan, &args[3], drain))
                        .collect();
                    (start, start.elapsed().as_secs_f64(), samples)
                })
            })
            .collect();
        let runs: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let first = runs.iter().map(|x| x.0).min().unwrap();
        let elapsed = runs
            .iter()
            .map(|x| (x.0 - first).as_secs_f64() + x.1)
            .fold(0., f64::max);
        println!("{elapsed}");
        for (_, _, samples) in runs {
            for (ms, cpu, rss) in samples {
                println!("{ms} {cpu} {rss}");
            }
        }
    });
}
