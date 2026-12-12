//! Soak test: index a tree (with document contents), then type 20,000 queries
//! letter by letter while files are created, renamed and deleted, and report
//! memory (RSS, Linux) and search latency per round. Memory must stay flat.
//!
//!     cargo run --release -p seek-core --example soak -- /usr /tmp/seek-soak
use seek_core::engine::Engine;
use seek_core::settings::{Paths, Settings};
use seek_core::Scope;
use std::time::{Duration, Instant};

fn status_mb(field: &str) -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find(|l| l.starts_with(field)).unwrap().split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
}

fn rss_mb() -> f64 {
    status_mb("VmRSS")
}

/// Memory that is Seek's own: without the pages of mapped files, which the OS can drop.
fn private_mb() -> f64 {
    status_mb("RssAnon")
}

#[global_allocator]
static A: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--worker") {
        let ok = seek_core::content::run_worker(args[2].as_ref(), args[3].as_ref(), args[4].as_ref());
        std::process::exit(if ok { 0 } else { 1 });
    }
    let tree = &args[1];
    let work = std::path::PathBuf::from(&args[2]);
    let churn = work.join("churn");
    std::fs::create_dir_all(&churn).unwrap();
    let paths = Paths::in_dirs(&work.join("cfg"), &work.join("cache"));
    let mut s = Settings::default();
    s.index.roots = vec![tree.clone(), churn.to_string_lossy().into()];
    s.index.external = false;
    s.index.contents = std::env::var("NOCONTENT").is_err();
    s.save(&paths.settings_file).unwrap();
    let e = Engine::new(paths);
    if std::env::var("INPROC").is_err() {
        // Read documents in a child process, as the app does.
        e.set_content_worker(std::sync::Arc::new(|list: &std::path::Path, cache: &std::path::Path, out: &std::path::Path, _c: &std::sync::atomic::AtomicBool| {
            std::process::Command::new(std::env::current_exe().unwrap()).arg("--worker").arg(list).arg(cache).arg(out).status().is_ok_and(|s| s.success())
        }));
    }
    e.start();
    let t = Instant::now();
    while e.status().scanning || e.status().indexed == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    // The document reader starts a moment after the scan ends.
    let wait = Instant::now();
    while e.status().content_building || (e.status().content_docs == 0 && e.settings().index.contents && wait.elapsed() < Duration::from_secs(120)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("indexed {} in {:?}, docs {}, rss {:.1} MB", e.status().indexed, t.elapsed(), e.status().content_docs, rss_mb());
    let words = ["lib", "python", "share", "doc", "readme", "conf", "zz", "a", "x86", "gnu", "test .py", "include/std", "invoice", "libc", "man", "local bin"];
    let mut lat = Vec::new();
    for round in 0..10 {
        for (i, w) in words.iter().cycle().take(2000).enumerate() {
            // type it letter by letter like a user
            let mut q = String::new();
            for ch in w.chars() {
                q.push(ch);
                let t = Instant::now();
                let r = e.search(&q, if i % 5 == 0 { Scope::File } else { Scope::All }, 50);
                lat.push(t.elapsed().as_micros() as u64);
                std::hint::black_box(r);
            }
            if i % 50 == 0 {
                // churn: create, rename, delete files
                let f = churn.join(format!("churn-{round}-{i}.txt"));
                std::fs::write(&f, format!("hello zanzibar {i}")).unwrap();
                let g = churn.join(format!("churn-{round}-{i}-r.txt"));
                let _ = std::fs::rename(&f, &g);
                if i % 100 == 0 {
                    let _ = std::fs::remove_file(&g);
                }
            }
        }
        if round % 3 == 2 {
            e.request_rescan(false);
        }
        std::thread::sleep(Duration::from_millis(400));
        lat.sort();
        println!(
            "round {round}: rss {:.1} MB (private {:.1}), engine says {} MB, indexed {}, p50 {} us, p99 {} us, max {} us",
            rss_mb(),
            private_mb(),
            e.status().memory_mb,
            e.status().indexed,
            lat[lat.len() / 2],
            lat[lat.len() * 99 / 100],
            lat[lat.len() - 1]
        );
        lat.clear();
    }
}
