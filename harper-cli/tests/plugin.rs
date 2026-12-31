//! Drives `harper-cli` with the `echo` example plugin (see `harper-plugin-api/examples`).
#![cfg(feature = "plugins")]

use std::path::PathBuf;
use std::process::{Command, Output};

fn build_echo() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .to_path_buf();
    let target_dir = root.join("target").join("plugin-fixtures");
    let built = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(&root)
        .args(["build", "--release", "-p", "harper-plugin-api"])
        .args(["--example", "echo", "--target", "wasm32-unknown-unknown"])
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .ok()?
        .success();
    if !built {
        assert!(
            std::env::var_os("CI").is_none(),
            "the echo plugin must build in CI"
        );
        eprintln!("skipping: could not build the echo plugin");
        return None;
    }
    Some(target_dir.join("wasm32-unknown-unknown/release/examples/echo.wasm"))
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harper-cli"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn lints_with_a_plugin_file() {
    let Some(wasm) = build_echo() else { return };
    let wasm = wasm.to_str().unwrap();

    let out = cli(&[
        "lint",
        "--plugin",
        wasm,
        "--format",
        "json",
        "Teh cat cat sat.",
    ]);
    // Like with the built-in rules, finding lints makes the exit status non-zero.
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let lints = json[0]["lints"].as_array().unwrap();
    assert_eq!(lints.len(), 2, "{json}");
    assert!(
        lints
            .iter()
            .any(|l| l["rule"] == "Teh" && l["char_start"] == 0 || l["span"]["char_start"] == 0)
    );

    // --only filters by the plugin's own rule names.
    let out = cli(&[
        "lint",
        "--plugin",
        wasm,
        "--only",
        "Repeat",
        "--format",
        "json",
        "Teh cat cat sat.",
    ]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let lints = json[0]["lints"].as_array().unwrap();
    assert_eq!(lints.len(), 1, "{json}");
    assert_eq!(lints[0]["rule"], "Repeat");
}

/// `--only` and `--ignore` reach the plugin as its config, as they do in harper-ls, so the
/// plugin does not even run a rule that is off. A rule it does not have is reported.
#[test]
fn rule_switches_are_sent_to_the_plugin() {
    let Some(wasm) = build_echo() else { return };
    let wasm = wasm.to_str().unwrap();

    let out = cli(&[
        "lint",
        "--plugin",
        wasm,
        "--ignore",
        "Teh",
        "--format",
        "json",
        "Teh cat cat sat.",
    ]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let lints = json[0]["lints"].as_array().unwrap();
    assert_eq!(lints.len(), 1, "{json}");
    assert_eq!(lints[0]["rule"], "Repeat");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .find("no rule named")
            .is_none()
    );

    let out = cli(&[
        "lint",
        "--plugin",
        wasm,
        "--only",
        "Typo",
        "--format",
        "json",
        "Teh cat cat sat.",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no rule named Typo"), "{stderr}");
    assert!(stderr.contains("No rules are enabled"), "{stderr}");
}

/// `words --plugin` lists the plugin's words, all of them, across the pages the host asks for.
#[test]
fn lists_the_words_of_a_plugin() {
    let Some(wasm) = build_echo() else { return };
    let out = cli(&["words", "--plugin", wasm.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let words: Vec<&str> = stdout.lines().collect();
    assert_eq!(words.len(), 45_000);
    assert_eq!(words[0], "\"w0\"");
    assert_eq!(words[44_999], "\"w44999\"");

    assert!(!cli(&["words", "--language", "auto"]).status.success());
    assert!(!cli(&["words", "--language", "Klingon"]).status.success());
    // Without a plugin, Harper's own English dictionary as before.
    let out = cli(&["words"]);
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .any(|w| w == "\"house\"")
    );
}

#[test]
fn unknown_language_is_an_error() {
    let out = cli(&["lint", "--language", "zz", "hello"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("harper-zz.wasm"));
}

/// A language id names a file in the plugin directory, so it cannot climb out of it. The check
/// comes before any file is touched.
#[test]
fn a_language_id_cannot_leave_the_plugin_directory() {
    let out = cli(&["plugin", "remove", "../escape"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a language id"));
}

#[test]
fn english_still_works_without_a_plugin() {
    let out = cli(&["lint", "--language", "en", "--count", "This is a test."]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The number of lints the plugin finds in `teh cat.`, with `dict_dir` holding the user's
/// dictionary files.
fn lints_in_teh_cat(wasm: &str, dict_dir: &std::path::Path) -> usize {
    let out = cli(&[
        "lint",
        "--plugin",
        wasm,
        "--user-dict-path",
        dict_dir.join("dictionary.txt").to_str().unwrap(),
        "--format",
        "json",
        "teh cat.",
    ]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    json[0]["lint_count"].as_u64().unwrap() as usize
}

#[test]
fn a_plugin_gets_the_shared_user_words() {
    let Some(wasm) = build_echo() else { return };
    let wasm = wasm.to_str().unwrap();
    let dir = std::env::temp_dir().join(format!("harper-cli-words-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    assert_eq!(lints_in_teh_cat(wasm, &dir), 1, "no words: teh is flagged");

    // The user dictionary is shared by all languages.
    std::fs::write(dir.join("dictionary.txt"), "teh\n").unwrap();
    assert_eq!(
        lints_in_teh_cat(wasm, &dir),
        0,
        "the shared word reaches `xx`"
    );

    // Earlier versions kept the words of `xx` in a file of its own; they still reach the plugin.
    std::fs::remove_file(dir.join("dictionary.txt")).unwrap();
    std::fs::write(dir.join("dictionary-xx.txt"), "teh\n").unwrap();
    assert_eq!(
        lints_in_teh_cat(wasm, &dir),
        0,
        "the word of `xx` from an earlier version reaches the plugin"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// Files are linted in parallel with one plugin: the own dictionary of a file reaches that file
/// only, whatever the order in which the threads get to it.
#[test]
fn a_files_own_words_reach_that_file_only() {
    let Some(wasm) = build_echo() else { return };
    let wasm = wasm.to_str().unwrap();
    let dir = std::env::temp_dir().join(format!("harper-cli-file-words-{}", std::process::id()));
    // As in harper-ls, a plugin's file dictionaries have a directory of their own, `-<id>`.
    let file_dicts = dir.join("file_dicts");
    let plugin_file_dicts = dir.join("file_dicts-xx");
    std::fs::create_dir_all(&file_dicts).unwrap();
    std::fs::create_dir_all(&plugin_file_dicts).unwrap();

    let mut files = Vec::new();
    for i in 0..24usize {
        let file = dir.join(format!("f{i:02}.txt"));
        std::fs::write(&file, "teh cat.\n").unwrap();
        // Every second file knows `teh` in the plugin's language; the name is the path, each part
        // followed by a `%`. The others know it in English only, which must not reach the plugin.
        let name: String = file
            .components()
            .filter(|c| !matches!(c, std::path::Component::RootDir))
            .map(|c| format!("{}%", c.as_os_str().to_string_lossy()))
            .collect();
        let dicts = if i.is_multiple_of(2) {
            &plugin_file_dicts
        } else {
            &file_dicts
        };
        std::fs::write(dicts.join(name), "teh\n").unwrap();
        files.push(file);
    }

    let mut args = vec![
        "lint".to_owned(),
        "--plugin".into(),
        wasm.to_owned(),
        "--user-dict-path".into(),
        dir.join("dictionary.txt").to_str().unwrap().to_owned(),
        "--file-dict-path".into(),
        file_dicts.to_str().unwrap().to_owned(),
        "--format".into(),
        "json".into(),
    ];
    args.extend(files.iter().map(|f| f.to_str().unwrap().to_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let out = cli(&args);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let results = json.as_array().unwrap();
    assert_eq!(results.len(), files.len());
    for result in results {
        let name = result["file"].as_str().unwrap();
        let i: usize = name[1..3].parse().unwrap();
        let expected = if i.is_multiple_of(2) { 0 } else { 1 };
        assert_eq!(result["lint_count"], expected, "{name}");
    }

    std::fs::remove_dir_all(&dir).ok();
}

/// Without `--fallback-language` a short text is taken to be in the system language, when a
/// plugin is installed for it.
#[test]
fn auto_assumes_the_system_language_for_short_text() {
    let Some(wasm) = build_echo() else { return };
    let dir = std::env::temp_dir().join(format!("harper-cli-fallback-{}", std::process::id()));
    let plugins = dir.join("harper/plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(&wasm, plugins.join("harper-xx.wasm")).unwrap();

    // English knows every word, so only the fallback makes it Echo's, whose rule is `Repeat`.
    let count = |locale: &str, extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_harper-cli"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("LC_ALL", locale)
            .args(["lint", "--language", "auto", "--format", "json"])
            .args(extra)
            .arg("The cat cat.")
            .output()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        json[0]["lints"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["rule"] == "Repeat")
            .count()
    };
    assert_eq!(count("xx_XX.UTF-8", &[]), 1);
    assert_eq!(count("fr_FR.UTF-8", &[]), 0);
    assert_eq!(count("C", &["--fallback-language", "Echo"]), 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// Text that neither the set language nor English explains is not linted, whichever language is
/// set; a note says so once.
#[test]
fn a_set_plugin_language_does_not_lint_unexplained_text() {
    let Some(wasm) = build_echo() else { return };
    let dir = std::env::temp_dir().join(format!("harper-cli-unexplained-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Echo misses each "teh", more than half of the words of the second paragraph.
    let note = dir.join("note.md");
    std::fs::write(
        &note,
        "The dog and teh cat sat here.\n\nTeh vrk teh zbl teh grk teh.\n",
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_harper-cli"))
        .env("XDG_CONFIG_HOME", &dir)
        .args(["lint", "--plugin", wasm.to_str().unwrap()])
        .args(["--format", "json"])
        .arg(&note)
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let lines: Vec<_> = json[0]["lints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [1], "{json}");
    let notes = String::from_utf8_lossy(&out.stderr);
    assert_eq!(notes.matches("not installed").count(), 1, "{notes}");
    std::fs::remove_dir_all(&dir).ok();
}
