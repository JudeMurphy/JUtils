//! Time independent command sequences. No shell, persistent workers or caches in JUtils.
use std::{
    fs::File,
    io,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{Barrier, OnceLock},
    thread,
    time::Instant,
};

fn stop(children: &mut [Child]) {
    for child in children {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn pipeline(
    step: &[String],
    input: &str,
    drain: bool,
    verify: bool,
    command: &impl Fn(&str) -> Command,
) -> io::Result<Vec<Child>> {
    let mut source: Stdio = File::open(input)?.into();
    let mut children = vec![];
    let mut stages = step.split(|s| s == "|").peekable();
    while let Some(args) = stages.next() {
        let Some((exe, argv)) = args.split_first() else {
            stop(&mut children);
            return Err(io::Error::other("missing pipeline stage"));
        };
        let upstream = stages.peek().is_some();
        let mut cmd = command(exe);
        cmd.args(argv).stdin(source).stdout(if drain || upstream {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        if verify {
            cmd.process_group(0).stderr(Stdio::piped());
        }
        let mut child = cmd.spawn().inspect_err(|_| stop(&mut children))?;
        source = if upstream {
            child.stdout.take().unwrap().into()
        } else {
            Stdio::null()
        };
        children.push(child);
    }
    Ok(children)
}

pub fn sequence(
    plan: &[String],
    expected: i32,
    input: &str,
    drain: bool,
    command: &impl Fn(&str) -> Command,
) -> io::Result<Sample> {
    let mut cpu = 0.;
    let mut rss = 0;
    let start = Instant::now();
    for step in plan.split(|s| s == ";") {
        let mut children = pipeline(step, input, drain, false, command)?;
        // A null destination lets some programs stop after a single match.
        // Draining before wait4 also avoids filling the pipe on larger outputs.
        if let Some(mut output) = children.last_mut().and_then(|p| p.stdout.take()) {
            std::io::copy(&mut output, &mut std::io::sink())
                .inspect_err(|_| stop(&mut children))?;
        }
        while let Some(p) = children.pop() {
            let mut status = 0;
            // wait4 returns resource use for this child only, even under concurrent load.
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            let pid = p.id() as libc::pid_t;
            // SAFETY: the live child owns pid and both writable pointers are valid.
            while unsafe { libc::wait4(pid, &mut status, 0, &mut usage) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    stop(&mut children);
                    return Err(e);
                }
            }
            if !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != expected {
                stop(&mut children);
                return Err(io::Error::other(format!(
                    "failed {step:?}, wait status {status}"
                )));
            }
            for t in [usage.ru_utime, usage.ru_stime] {
                cpu += t.tv_sec as f64 * 1000. + t.tv_usec as f64 / 1000.;
            }
            rss = rss.max(usage.ru_maxrss);
        }
    }
    Ok((start.elapsed().as_secs_f64() * 1000., cpu, rss))
}

pub type Sample = (f64, f64, i64);

pub fn measure(
    jobs: usize,
    rounds: usize,
    input: &str,
    plan: &[String],
    drain: bool,
    command: impl Fn(&str) -> Command + Sync,
) -> io::Result<(f64, Vec<Sample>)> {
    workers(jobs, rounds, |_| sequence(plan, 0, input, drain, &command))
}

pub fn workers(
    jobs: usize,
    rounds: usize,
    execute: impl Fn(usize) -> io::Result<Sample> + Sync,
) -> io::Result<(f64, Vec<Sample>)> {
    let worker = |job| {
        let start = Instant::now();
        let results = (0..rounds)
            .map(|round| execute(job * rounds + round))
            .collect::<io::Result<Vec<_>>>()?;
        Ok((start, Instant::now(), results))
    };
    if jobs == 1 {
        let (start, end, rows) = worker(0)?;
        return Ok(((end - start).as_secs_f64(), rows));
    }
    let gate = OnceLock::<Option<Barrier>>::new();
    thread::scope(|scope| {
        let worker = &worker;
        let gate = &gate;
        let handles = (0..jobs)
            .map(|job| {
                thread::Builder::new().spawn_scoped(scope, move || {
                    let ready = gate
                        .wait()
                        .as_ref()
                        .ok_or_else(|| io::Error::other("worker startup failed"))?;
                    ready.wait();
                    worker(job)
                })
            })
            .collect::<io::Result<Vec<_>>>();
        // Unblock earlier workers even if the OS refuses a thread.
        gate.set(handles.is_ok().then(|| Barrier::new(jobs)))
            .unwrap();
        let handles = handles?;
        let runs = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<io::Result<Vec<_>>>()?;
        let start = runs.iter().map(|r| r.0).min().unwrap();
        let end = runs.iter().map(|r| r.1).max().unwrap();
        Ok((
            (end - start).as_secs_f64(),
            runs.into_iter().flat_map(|r| r.2).collect(),
        ))
    })
}
