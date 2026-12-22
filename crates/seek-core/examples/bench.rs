//! Index a real folder tree and time searches the way a user types.
//!
//!     cargo run --release -p seek-core --example bench -- C:\Users\me
//!
//! Optional: `--copies N` replicates the index N times to simulate a bigger disk.

use seek_core::index::{Index, NO_PARENT};
use seek_core::rules::Rules;
use seek_core::search::{ParsedQuery, SearchOpts};
use seek_core::{walk, Kind, Scope};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = args.iter().find(|a| !a.starts_with("--") && a.parse::<usize>().is_err()).cloned().unwrap_or_else(|| seek_core::settings::home().to_string_lossy().into_owned());
    let copies: usize = args.iter().position(|a| a == "--copies").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(1);

    let rules = Rules::new(&seek_core::Settings::default().index.skip, false);
    let (progress, cancel) = (AtomicUsize::new(0), AtomicBool::new(false));
    let ctx = walk::WalkCtx { rules: &rules, progress: &progress, cancel: &cancel };

    let t = Instant::now();
    let pool = rayon::ThreadPoolBuilder::new().stack_size(16 << 20).build().unwrap();
    let node = pool.install(|| walk::walk(&root, &ctx));
    let walk_ms = t.elapsed().as_millis();
    let (n, bytes) = walk::count(&node);

    // Quick re-index of the same tree with nothing changed (what "Re-index now" does).
    {
        let mut idx = Index::new();
        let rid = idx.push(&root, NO_PARENT, Kind::Folder, 0, false, true);
        walk::flatten(pool.install(|| walk::walk(&root, &ctx)), rid, &mut idx);
        idx.finish();
        let t = Instant::now();
        let prior = walk::Prior::new(&idx, i64::MAX / 2);
        let prior_ms = t.elapsed().as_millis();
        let t = Instant::now();
        let quick = pool.install(|| walk::walk_quick(&root, prior.root(&root), &ctx, &prior));
        println!("quick re-index (nothing changed): {} ms walk + {prior_ms} ms setup, {} entries (full walk: {walk_ms} ms)", t.elapsed().as_millis(), walk::count(&quick).0);
    }

    let t = Instant::now();
    let mut idx = Index::with_capacity(n * copies + copies, bytes * copies);
    let mut node = Some(node);
    for c in 0..copies {
        let rid = idx.push(&format!("{root}{c}"), NO_PARENT, Kind::Folder, 0, false, true);
        let nd = if c + 1 == copies { node.take().unwrap() } else { pool.install(|| walk::walk(&root, &ctx)) };
        walk::flatten(nd, rid, &mut idx);
    }
    idx.finish();
    let build_ms = t.elapsed().as_millis();
    let t = Instant::now();
    idx.build_lookup();
    let lookup_ms = t.elapsed().as_millis();

    println!("root            {root}");
    println!("walk            {n} entries in {walk_ms} ms ({:.0}k entries/s)", n as f64 / walk_ms.max(1) as f64);
    println!("index           {} entries, built in {build_ms} ms, lookup map {lookup_ms} ms", idx.live());
    println!("memory          {:.1} MB ({:.0} bytes/entry incl. lookup map)", idx.memory_bytes() as f64 / 1e6, idx.memory_bytes() as f64 / idx.len() as f64);

    let tmp = std::env::temp_dir().join("seek-bench-index.bin");
    let t = Instant::now();
    seek_core::persist::save_index(&tmp, &idx, 1).unwrap();
    let save_ms = t.elapsed().as_millis();
    let t = Instant::now();
    let loaded = seek_core::persist::load_index(&tmp, 1).unwrap();
    println!(
        "cache           save {save_ms} ms, load {} ms ({} entries, {:.1} MB on disk)",
        t.elapsed().as_millis(),
        loaded.live(),
        std::fs::metadata(&tmp).unwrap().len() as f64 / 1e6
    );
    let _ = std::fs::remove_file(&tmp);

    let cancel = AtomicU64::new(1);
    let now = seek_core::types::unix_now();
    let cutoff = seek_core::format::start_of_yesterday();
    println!("\ntyping (fresh = full scan, refine = filter previous keystroke's matches)");
    for word in ["invoice", "report", "main", "readme"] {
        let mut prev: Option<(ParsedQuery, Vec<u32>)> = None;
        for len in 1..=word.len() {
            let text = &word[..len];
            let q = ParsedQuery::parse(text, true, true);
            let cands = prev.as_ref().filter(|(pq, _)| q.refines(pq)).map(|(_, ids)| ids.as_slice());
            let mode = if cands.is_some() { "refine" } else { "fresh " };
            let o = SearchOpts { scope: Scope::All, recent_cutoff: cutoff, now, candidates: cands, k: 300 };
            let t = Instant::now();
            let r = pool.install(|| idx.search(&q, &o, &cancel, 1)).unwrap();
            let us = t.elapsed().as_micros();
            println!("  {text:<10} {mode} {us:>7} µs  {:>8} matches  top: {}", r.total, r.top.first().map(|&(_, id)| idx.name(id)).unwrap_or("-"));
            prev = Some((q, r.ids));
        }
    }

    println!("\nworst case: every query from scratch (no refinement), 20 runs each");
    for text in ["e", "in", "inv", "invoice", "finance inv", "docs/rep", "xyzzyq", "inv -backup", r"/inv.*\.pdf$/", r"/e/", "inv*.pdf", "guide+inv*.pdf"] {
        let q = ParsedQuery::parse(text, true, true);
        let o = SearchOpts { scope: Scope::All, recent_cutoff: cutoff, now, candidates: None, k: 300 };
        let mut times: Vec<u128> = (0..20)
            .map(|_| {
                let t = Instant::now();
                pool.install(|| idx.search(&q, &o, &cancel, 1)).unwrap();
                t.elapsed().as_micros()
            })
            .collect();
        times.sort();
        println!("  {text:<12} median {:>7} µs   p95 {:>7} µs", times[10], times[18]);
    }
}
