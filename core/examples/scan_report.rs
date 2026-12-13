//! Headless scan, for checking real numbers without the GUI.
//! `cargo run --example scan_report -p dustbunny-core`

use std::sync::atomic::{AtomicBool, AtomicU64};

fn main() {
    let progress = AtomicU64::new(0);
    let cancel = AtomicBool::new(false);
    let rules = dustbunny_core::load_rules();
    println!("rules: {}", rules.len());
    let t = std::time::Instant::now();
    let report = dustbunny_core::scan(&rules, &[], &progress, &cancel);
    for r in &report.rules {
        println!(
            "{:<20} {:>10}  {:>6} items  checked={} tier={:?}",
            r.id,
            human(r.bytes),
            r.items.len(),
            r.checked,
            r.tier
        );
        for it in r.items.iter().take(3) {
            println!("    {}  {}", human(it.bytes), it.path.display());
        }
    }
    println!(
        "cleanable={} skipped={} entries={} in {:.1}s",
        human(report.cleanable()),
        report.skipped,
        progress.load(std::sync::atomic::Ordering::Relaxed),
        t.elapsed().as_secs_f64()
    );
}

fn human(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1}{}", U[i])
}
