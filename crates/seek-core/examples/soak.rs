//! Soak test: index a tree (with document contents), then type 20,000 queries
//! letter by letter while files are created, renamed and deleted, and report
//! memory (RSS, Linux) and search latency per round. Memory must stay flat.
//!
//!     cargo run --release -p seek-core --example soak -- /usr /tmp/seek-soak
use seek_core::engine::Engine;
use seek_core::settings::{Paths, Settings};
use seek_core::Scope;
use std::time::{Duration, Instant};

fn rss_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find(|l| l.starts_with("VmRSS")).unwrap().split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
}

#[global_allocator]
static A: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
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
    e.start();
    let t = Instant::now();
    while e.status().scanning || e.status().indexed == 0 { std::thread::sleep(Duration::from_millis(50)); }
    while e.status().content_building { std::thread::sleep(Duration::from_millis(50)); }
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
                if i % 100 == 0 { let _ = std::fs::remove_file(&g); }
            }
        }
        if round % 3 == 2 { e.request_rescan(false); }
        std::thread::sleep(Duration::from_millis(400));
        lat.sort();
        println!("round {round}: rss {:.1} MB, engine says {} MB, indexed {}, p50 {} us, p99 {} us, max {} us", rss_mb(), e.status().memory_mb, e.status().indexed, lat[lat.len()/2], lat[lat.len()*99/100], lat[lat.len()-1]);
        lat.clear();
    }
}
