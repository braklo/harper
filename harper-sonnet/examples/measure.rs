//! Measures the C ABI the Sonnet plugin calls: wait for the first word, time
//! per word (unseen words and repeated ones) and resident memory.
//! Usage: cargo run --release --example measure -- <language> <text file>
use std::time::Instant;

use harper_sonnet::*;

fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .unwrap_or(0)
        / 1024
}

fn correct(sp: *const HarperSpeller, w: &str) -> bool {
    unsafe { harper_sonnet_is_correct(sp, w.as_ptr(), w.len()) != 0 }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lang = std::ffi::CString::new(args[1].as_str()).unwrap();
    let text = std::fs::read_to_string(&args[2]).unwrap();
    let mut words: Vec<&str> = Vec::new();
    for w in text.split(|c: char| !c.is_alphabetic()) {
        if !w.is_empty() && !words.contains(&w) {
            words.push(w);
        }
    }
    let before = rss_mb();
    let sp = unsafe { harper_sonnet_new(lang.as_ptr()) };
    assert!(!sp.is_null(), "no speller");

    let t = Instant::now();
    correct(sp, words[0]);
    let first = t.elapsed();
    let loaded = rss_mb();

    let rest = &words[1..];
    let t = Instant::now();
    let mut wrong = 0;
    for w in rest {
        if !correct(sp, w) {
            wrong += 1;
        }
    }
    let unseen = t.elapsed();
    let t = Instant::now();
    for w in rest {
        correct(sp, w);
    }
    let cached = t.elapsed();

    let misspelled: Vec<&&str> = rest.iter().filter(|w| !correct(sp, w)).take(20).collect();
    let t = Instant::now();
    let mut n = 0;
    for w in &misspelled {
        let mut len = 0usize;
        let p = unsafe { harper_sonnet_suggest(sp, w.as_ptr(), w.len(), &mut len) };
        unsafe { harper_sonnet_string_free(p, len) };
        n += 1;
    }
    let suggest = t.elapsed();

    println!(
        "{}: RSS before {before} MB, after first word {loaded} MB, after all {} MB",
        args[1],
        rss_mb()
    );
    println!("first word {:.0} ms", first.as_secs_f64() * 1000.0);
    println!(
        "{} unseen words: {:.3} ms/word ({wrong} misspelled); repeated {:.4} ms/word; suggest (cached verdict) {:.3} ms/word over {n}",
        rest.len(),
        unseen.as_secs_f64() * 1000.0 / rest.len() as f64,
        cached.as_secs_f64() * 1000.0 / rest.len() as f64,
        suggest.as_secs_f64() * 1000.0 / n.max(1) as f64
    );
    if std::env::var_os("SHOW").is_some() {
        let all: Vec<&&str> = rest.iter().filter(|w| !correct(sp, w)).collect();
        println!("misspelled: {all:?}");
    }
    unsafe { harper_sonnet_free(sp) };
}
