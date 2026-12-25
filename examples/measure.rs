//! Standalone interface to the same timing loop used by the benchmark driver.
#[path = "../bench/measure.rs"]
mod measure;
use std::{env, process::Command};

fn main() {
    let args: Vec<_> = env::args().collect();
    let jobs: usize = args[1].parse().unwrap();
    let rounds: usize = args[2].parse().unwrap();
    let drain = args[4] == "--drain";
    let plan = &args[4 + usize::from(drain)..];
    assert!(jobs > 0 && rounds > 0 && !plan.is_empty());
    let (elapsed, rows) = measure::measure(jobs, rounds, &args[3], plan, drain, |name| {
        Command::new(name)
    })
    .unwrap();
    println!("{elapsed}");
    for (ms, cpu, rss) in rows {
        println!("{ms} {cpu} {rss}");
    }
}
