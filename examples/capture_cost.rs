//! Read only process counters. Never opens the Capy database or captures the desktop.
use anyhow::{Context, Result};
use capy::daemon::{process_resource_usage, read_running_pid};
use std::path::Path;
use std::time::{Duration, Instant};
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args
        .next()
        .context("usage: capture_cost <capyd.pid path> <seconds>")?;
    let pid = read_running_pid(Path::new(&file)).context("capyd not running")?;
    let seconds = args.next().context("missing duration")?.parse::<u64>()?;
    anyhow::ensure!(
        (1..=86400).contains(&seconds),
        "duration outside 1..86400 seconds"
    );
    let sample = || {
        anyhow::ensure!(
            read_running_pid(Path::new(&file)) == Some(pid),
            "daemon restarted"
        );
        process_resource_usage(pid).context("cannot sample process")
    };
    let first = sample()?;
    let mut prev = first.cpu_time_secs;
    let start = Instant::now();
    let mut last = start;
    let mut peak = 0f64;
    let mut rss = Vec::new();
    let mut footprint = 0;
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
        let s = sample()?;
        let now = Instant::now();
        peak = peak.max(100.0 * (s.cpu_time_secs - prev) / now.duration_since(last).as_secs_f64());
        last = now;
        prev = s.cpu_time_secs;
        rss.push(s.rss_bytes);
        footprint = footprint.max(s.phys_footprint_bytes.unwrap_or_default());
    }
    rss.sort_unstable();
    let elapsed = start.elapsed().as_secs_f64();
    println!(
        "{}",
        serde_json::json!({
          "elapsed_s":elapsed,"cpu_pct":100.0*(prev-first.cpu_time_secs)/elapsed,
          "peak_cpu_pct":peak,"rss_p95_bytes":rss[(rss.len()*95).div_ceil(100)-1],
          "peak_rss_bytes":rss.last(),"peak_footprint_bytes":footprint
        })
    );
    Ok(())
}
