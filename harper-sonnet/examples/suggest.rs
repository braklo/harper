//! Prints the suggestions for each word given on the command line.
//! Usage: cargo run --release --example suggest -- <language> <word>...
use harper_sonnet::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lang = std::ffi::CString::new(args[1].as_str()).unwrap();
    let sp = unsafe { harper_sonnet_new(lang.as_ptr()) };
    assert!(!sp.is_null(), "no speller");
    for w in &args[2..] {
        let ok = unsafe { harper_sonnet_is_correct(sp, w.as_ptr(), w.len()) } != 0;
        let mut len = 0usize;
        let p = unsafe { harper_sonnet_suggest(sp, w.as_ptr(), w.len(), &mut len) };
        let list = if p.is_null() {
            String::new()
        } else {
            let s = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) })
                .replace('\n', ", ");
            unsafe { harper_sonnet_string_free(p, len) };
            s
        };
        println!("{w}: {} {list}", if ok { "correct" } else { "misspelled:" });
    }
    unsafe { harper_sonnet_free(sp) };
}
