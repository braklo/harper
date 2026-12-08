//! Harper as a spell-checking backend for KDE Sonnet.
//!
//! This crate is the Rust half of the Sonnet plugin in `plugin/`. It exposes a
//! small C ABI that the C++ `Sonnet::SpellerPlugin` calls word by word.
//!
//! English is checked by Harper's core (`SpellCheck`). Every other language
//! comes from a language plugin (`harper-<id>.wasm`) in the same directory
//! `harper-ls` reads, `$XDG_CONFIG_HOME/harper/plugins` (override with
//! `HARPER_SONNET_PLUGIN_DIR`), run by `harper-plugin-host`. So a word is
//! judged in KWrite exactly as in `harper-ls` and the browser extensions.
//!
//! Design constraints, all because the plugin lives inside every KDE
//! application that checks spelling:
//!
//! - Each language loads at most once per process, on the first checked
//!   word. That word waits for the load; a background load left opened files
//!   without underlines (see `Shared::ensure_loaded`).
//! - A panic must never cross into C++: every entry point catches it and
//!   answers "correct" / "no suggestions". The crate is built with
//!   `panic = "unwind"` for that reason (see `Cargo.toml`).
//! - Personal words go to the same file `harper-ls` uses
//!   (`~/.config/harper-ls/dictionary.txt`, `dictionary-<id>.txt` for a
//!   plugin language), so Kate and the KDE applications share them.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use harper_core::linting::{LintGroup, LintKind, Linter, Suggestion};
use harper_core::parsers::PlainEnglish;
use harper_core::spell::{FstDictionary, MergedDictionary, MutableDictionary};
use harper_core::{Dialect, DictWordMetadata, Document};
use harper_plugin_api::{LintRequest, PluginConfig, PluginSuggestion};
use harper_plugin_host::{LoadedPlugin, PluginHost};

/// Upper bound for the per-language verdict cache before it is cleared.
const CACHE_LIMIT: usize = 50_000;

/// What a Sonnet language code (`sk_SK`, `en_GB`, `de_CH`) is checked with.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    English(Dialect),
    /// Plugin id (`sk`, `de`) and the code as a BCP 47 tag, to pick a dialect.
    Plugin {
        id: String,
        tag: String,
    },
}

impl Target {
    fn parse(code: &str) -> Option<Self> {
        let tag = code.split(['.', '@']).next()?.replace('_', "-");
        let mut parts = tag.split('-');
        let primary = parts.next()?.to_ascii_lowercase();
        let region = parts.next().map(str::to_ascii_uppercase);
        if primary.is_empty() || !primary.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        if primary == "en" {
            let dialect = match region.as_deref() {
                Some("GB") => Dialect::British,
                Some("CA") => Dialect::Canadian,
                Some("AU") => Dialect::Australian,
                Some("IN") => Dialect::Indian,
                _ => Dialect::American,
            };
            return Some(Target::English(dialect));
        }
        Some(Target::Plugin { id: primary, tag })
    }

    /// The language id `harper-ls` uses for the user dictionary name.
    fn language_id(&self) -> &str {
        match self {
            Target::English(_) => "en",
            Target::Plugin { id, .. } => id,
        }
    }
}

fn plugin_dir() -> Option<PathBuf> {
    std::env::var_os("HARPER_SONNET_PLUGIN_DIR")
        .map(PathBuf::from)
        .or_else(harper_plugin_host::default_plugin_dir)
}

fn plugin_path(id: &str) -> Option<PathBuf> {
    Some(plugin_dir()?.join(format!("harper-{id}.wasm")))
}

/// One WebAssembly engine per process, started with the first plugin language.
static HOST: LazyLock<Option<PluginHost>> = LazyLock::new(|| match PluginHost::new() {
    Ok(host) => Some(host),
    Err(e) => {
        eprintln!("harper-sonnet: could not start the plugin runtime: {e}");
        None
    }
});

/// Everything needed to check words of one language, built once per process.
enum Engine {
    English {
        dictionary: Arc<MergedDictionary>,
        linter: LintGroup,
    },
    Plugin {
        plugin: LoadedPlugin,
        dialect: Option<String>,
        config: Option<PluginConfig>,
        user_words: Vec<String>,
    },
}

/// `None` = the word is correct, `Some(suggestions)` = it is misspelled.
type Verdict = Option<Vec<String>>;

/// State shared by every speller of one language in this process.
struct Shared {
    target: Target,
    key: String,
    /// Completed once the dictionary has been loaded (first checked word).
    loaded: std::sync::Once,
    engine: Mutex<Option<Engine>>,
    /// Words added during this process (personal and session).
    extra_words: Mutex<HashSet<String>>,
    cache: Mutex<HashMap<String, Verdict>>,
}

/// Opaque handle given to C++.
pub struct HarperSpeller {
    shared: Arc<Shared>,
}

static SHARED: LazyLock<Mutex<HashMap<String, Arc<Shared>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The `harper-ls` user dictionary for a language, honouring
/// `HARPER_SONNET_USER_DICT` (base path, used by tests) and `XDG_CONFIG_HOME`.
/// Same naming as `harper-ls` `Backend::language_path`: English keeps the base
/// name, any other language gets `-<id>` before the extension.
fn user_dict_path(language_id: &str) -> Option<PathBuf> {
    let base = if let Some(p) = std::env::var_os("HARPER_SONNET_USER_DICT") {
        PathBuf::from(p)
    } else {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        config.join("harper-ls").join("dictionary.txt")
    };
    if language_id == "en" {
        return Some(base);
    }
    let name = match base.extension() {
        Some(ext) => format!(
            "{}-{language_id}.{}",
            base.file_stem()?.to_string_lossy(),
            ext.to_string_lossy()
        ),
        None => format!("{}-{language_id}", base.file_name()?.to_string_lossy()),
    };
    Some(base.with_file_name(name))
}

fn read_word_list(path: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn build_english(dialect: Dialect, user_words: &[String]) -> Option<Engine> {
    let mut merged = MergedDictionary::new();
    merged.add_dictionary(FstDictionary::curated());
    if !user_words.is_empty() {
        let mut user = MutableDictionary::new();
        user.extend_words(user_words.iter().map(|w| {
            (
                w.chars().collect::<Vec<char>>(),
                DictWordMetadata::default(),
            )
        }));
        merged.add_dictionary(Arc::new(user));
    }
    let dictionary = Arc::new(merged);
    let mut linter = LintGroup::new_curated(dictionary.clone(), dialect);
    linter.set_all_rules_to(Some(false));
    if !linter.contains_key("SpellCheck") {
        eprintln!("harper-sonnet: the core has no SpellCheck rule");
        return None;
    }
    linter.config.set_rule_enabled("SpellCheck", true);
    Some(Engine::English { dictionary, linter })
}

fn build_plugin(id: &str, tag: &str, user_words: Vec<String>) -> Option<Engine> {
    let host = HOST.as_ref()?;
    let path = plugin_path(id)?;
    let loaded = match harper_plugin_host::default_cache_dir() {
        Some(cache) => host.load_file_cached(&path, cache),
        None => host.load_file(&path),
    };
    let plugin = match loaded {
        Ok(p) if p.info().id == id => p,
        Ok(p) => {
            eprintln!(
                "harper-sonnet: {} is a plugin for `{}`, not `{id}`",
                path.display(),
                p.info().id
            );
            return None;
        }
        Err(e) => {
            eprintln!("harper-sonnet: could not load {}: {e}", path.display());
            return None;
        }
    };
    let dialect = plugin.info().dialect_named(tag).map(|d| d.id.clone());
    // Sonnet asks about spelling only: switch off the plugin's other rules so
    // that a word does not run through the grammar checks too. A plugin that
    // cannot list its rules is asked with its defaults (lints are filtered by
    // kind anyway).
    let config = plugin.default_config().ok().map(|mut config| {
        for (rule, enabled) in config.iter_mut() {
            if !rule.contains("Spell") {
                *enabled = Some(false);
            }
        }
        config
    });
    Some(Engine::Plugin {
        plugin,
        dialect,
        config,
        user_words,
    })
}

fn build_engine(target: &Target) -> Option<Engine> {
    let user_words = user_dict_path(target.language_id())
        .map(|p| read_word_list(&p))
        .unwrap_or_default();
    match target {
        Target::English(dialect) => build_english(*dialect, &user_words),
        Target::Plugin { id, tag } => build_plugin(id, tag, user_words),
    }
}

/// Sonnet replaces the whole word, so rebuild it with the lint's character
/// span replaced (the span may be part of the word).
fn replace_span(word: &str, start: usize, end: usize, with: &str) -> String {
    let source: Vec<char> = word.chars().collect();
    let start = start.min(source.len());
    let end = end.clamp(start, source.len());
    let mut fixed: String = source[..start].iter().collect();
    fixed.push_str(with);
    fixed.extend(source[end..].iter());
    fixed
}

impl Engine {
    /// `None` when the plugin failed (the word then counts as correct and is
    /// not cached, so the next call tries again).
    fn check(&mut self, word: &str) -> Option<Verdict> {
        let mut misspelled = false;
        let mut suggestions: Vec<String> = Vec::new();
        let mut push = |s: String| {
            if !suggestions.contains(&s) {
                suggestions.push(s);
            }
        };
        match self {
            Engine::English { dictionary, linter } => {
                let document = Document::new(word, &PlainEnglish, dictionary.as_ref());
                for lint in linter.lint(&document) {
                    if lint.lint_kind != LintKind::Spelling {
                        continue;
                    }
                    misspelled = true;
                    for suggestion in &lint.suggestions {
                        if let Suggestion::ReplaceWith(chars) = suggestion {
                            let with: String = chars.iter().collect();
                            push(replace_span(word, lint.span.start, lint.span.end, &with));
                        }
                    }
                }
            }
            Engine::Plugin {
                plugin,
                dialect,
                config,
                user_words,
            } => {
                let mut req = LintRequest::plain(word);
                req.dialect = dialect.clone();
                req.config = config.clone();
                req.user_words = Some(user_words.clone());
                let lints = match plugin.lint(&req) {
                    Ok(lints) => lints,
                    Err(e) => {
                        eprintln!("harper-sonnet: plugin failed on a word: {e}");
                        return None;
                    }
                };
                for lint in lints {
                    if lint.kind != "Spelling" {
                        continue;
                    }
                    misspelled = true;
                    for suggestion in &lint.suggestions {
                        if let PluginSuggestion::ReplaceWith(with) = suggestion {
                            push(replace_span(word, lint.span.0, lint.span.1, with));
                        }
                    }
                }
            }
        }
        Some(misspelled.then_some(suggestions))
    }
}

impl Shared {
    fn get_or_start(code: &str) -> Option<Arc<Shared>> {
        let target = Target::parse(code)?;
        if let Target::Plugin { id, .. } = &target
            && !plugin_path(id).is_some_and(|p| p.is_file())
        {
            // No plugin for this language: Sonnet keeps it with Hunspell.
            return None;
        }
        let key = code.to_ascii_lowercase().replace('-', "_");

        let mut all = SHARED.lock().ok()?;
        if let Some(existing) = all.get(&key) {
            return Some(existing.clone());
        }

        let shared = Arc::new(Shared {
            target,
            key: key.clone(),
            loaded: std::sync::Once::new(),
            engine: Mutex::new(None),
            extra_words: Mutex::new(HashSet::new()),
            cache: Mutex::new(HashMap::new()),
        });
        all.insert(key, shared.clone());
        Some(shared)
    }

    /// Load the language on the first checked word, once, in the calling
    /// thread. The first word in a language blocks for the load (BK 5. 11.):
    /// a background load let KTextEditor check an opened file while every word
    /// still counted as correct, and it never rechecked it, so nothing got
    /// underlined. Loading is still deferred to the first word, not to speller
    /// creation: Sonnet creates spellers for languages it never ends up using.
    fn ensure_loaded(&self) {
        self.loaded.call_once(|| {
            let built = catch_unwind(|| build_engine(&self.target)).unwrap_or_else(|_| {
                eprintln!("harper-sonnet: loading {} panicked", self.key);
                None
            });
            if built.is_none() {
                eprintln!(
                    "harper-sonnet: {} not available, every word counts as correct",
                    self.key
                );
            }
            if let (Some(engine), Ok(mut slot)) = (built, self.engine.lock()) {
                *slot = Some(engine);
            }
        });
    }

    fn is_ready(&self) -> bool {
        self.engine.lock().map(|e| e.is_some()).unwrap_or(false)
    }

    /// `None` when the language failed to load or the plugin failed.
    fn verdict(&self, word: &str) -> Option<Verdict> {
        self.ensure_loaded();
        if self
            .extra_words
            .lock()
            .map(|w| w.contains(word))
            .unwrap_or(false)
        {
            return Some(None);
        }
        if let Some(cached) = self.cache.lock().ok()?.get(word) {
            return Some(cached.clone());
        }

        let verdict = {
            let mut engine = self.engine.lock().ok()?;
            engine.as_mut()?.check(word)?
        };

        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= CACHE_LIMIT {
                cache.clear();
            }
            cache.insert(word.to_string(), verdict.clone());
        }
        Some(verdict)
    }

    fn add_word(&self, word: &str) {
        if let Ok(mut words) = self.extra_words.lock() {
            words.insert(word.to_string());
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.remove(word);
        }
    }

    /// Append the word to the shared `harper-ls` user dictionary, keeping its
    /// format (one word per line, sorted, as `save_dict` writes it).
    fn persist_word(&self, word: &str) -> bool {
        let Some(path) = user_dict_path(self.target.language_id()) else {
            return false;
        };
        let mut words = read_word_list(&path);
        if words.iter().any(|w| w == word) {
            return true;
        }
        words.push(word.to_string());
        words.sort();
        let mut text = words.join("\n");
        text.push('\n');

        if let Some(parent) = path.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        // Write to a temporary file and rename, so a concurrent reader
        // (harper-ls in Kate) never sees a half-written list.
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_ok()
    }
}

/// Run `f`, turning a panic into `fallback`.
fn guarded<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// # Safety
/// `ptr` must point to `len` readable bytes (or be null with `len == 0`).
unsafe fn word_from<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// Create a speller for a Sonnet language code such as `sk_SK`, `en_US` or
/// `de_DE`. The language loads on its first checked word. Returns null for a
/// language that is neither English nor has a plugin installed.
///
/// # Safety
/// `language` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_new(language: *const c_char) -> *mut HarperSpeller {
    if language.is_null() {
        return std::ptr::null_mut();
    }
    let code = unsafe { CStr::from_ptr(language) }
        .to_string_lossy()
        .into_owned();
    guarded(std::ptr::null_mut(), || match Shared::get_or_start(&code) {
        Some(shared) => Box::into_raw(Box::new(HarperSpeller { shared })),
        None => std::ptr::null_mut(),
    })
}

/// 1 when a speller for this Sonnet language code can be created: English,
/// or a language whose plugin is installed. Loads nothing.
///
/// # Safety
/// `language` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_has_language(language: *const c_char) -> c_int {
    if language.is_null() {
        return 0;
    }
    let code = unsafe { CStr::from_ptr(language) }
        .to_string_lossy()
        .into_owned();
    guarded(0, || {
        c_int::from(match Target::parse(&code) {
            Some(Target::English(_)) => true,
            Some(Target::Plugin { id, .. }) => plugin_path(&id).is_some_and(|p| p.is_file()),
            None => false,
        })
    })
}

/// # Safety
/// `speller` must come from [`harper_sonnet_new`] and not be freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_free(speller: *mut HarperSpeller) {
    if !speller.is_null() {
        let _ = guarded((), || drop(unsafe { Box::from_raw(speller) }));
    }
}

/// 1 when the dictionary of this speller is loaded, 0 before the first word.
///
/// # Safety
/// `speller` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_is_ready(speller: *const HarperSpeller) -> c_int {
    let Some(speller) = (unsafe { speller.as_ref() }) else {
        return 0;
    };
    guarded(0, || c_int::from(speller.shared.is_ready()))
}

/// 1 = correct (also on any error), 0 = misspelled. The first call per
/// language blocks until the dictionary is loaded.
///
/// # Safety
/// `speller` must be a live handle; `word` must point to `len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_is_correct(
    speller: *const HarperSpeller,
    word: *const u8,
    len: usize,
) -> c_int {
    let (Some(speller), Some(word)) =
        (unsafe { speller.as_ref() }, unsafe { word_from(word, len) })
    else {
        return 1;
    };
    guarded(1, || match speller.shared.verdict(word) {
        Some(Some(_)) => 0,
        _ => 1,
    })
}

/// Suggestions for a word as UTF-8, one per line, or null when there are
/// none. `out_len` receives the length in bytes. Free with
/// [`harper_sonnet_string_free`].
///
/// # Safety
/// `speller` must be a live handle; `word` must point to `len` bytes of UTF-8;
/// `out_len` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_suggest(
    speller: *const HarperSpeller,
    word: *const u8,
    len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    if out_len.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { *out_len = 0 };
    let (Some(speller), Some(word)) =
        (unsafe { speller.as_ref() }, unsafe { word_from(word, len) })
    else {
        return std::ptr::null_mut();
    };
    let joined = guarded(None, || match speller.shared.verdict(word) {
        Some(Some(list)) if !list.is_empty() => Some(list.join("\n")),
        _ => None,
    });
    match joined {
        Some(text) => {
            let mut bytes = text.into_bytes().into_boxed_slice();
            unsafe { *out_len = bytes.len() };
            let ptr = bytes.as_mut_ptr();
            std::mem::forget(bytes);
            ptr
        }
        None => std::ptr::null_mut(),
    }
}

/// # Safety
/// `ptr` and `len` must come from one [`harper_sonnet_suggest`] call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_string_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        let _ = guarded((), || {
            drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) })
        });
    }
}

/// Accept the word in this process and store it in the shared user dictionary.
/// Returns 1 on success.
///
/// # Safety
/// As for [`harper_sonnet_is_correct`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_add_personal(
    speller: *const HarperSpeller,
    word: *const u8,
    len: usize,
) -> c_int {
    let (Some(speller), Some(word)) =
        (unsafe { speller.as_ref() }, unsafe { word_from(word, len) })
    else {
        return 0;
    };
    guarded(0, || {
        speller.shared.add_word(word);
        c_int::from(speller.shared.persist_word(word))
    })
}

/// Accept the word for the rest of this process only. Returns 1 on success.
///
/// # Safety
/// As for [`harper_sonnet_is_correct`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn harper_sonnet_add_session(
    speller: *const HarperSpeller,
    word: *const u8,
    len: usize,
) -> c_int {
    let (Some(speller), Some(word)) =
        (unsafe { speller.as_ref() }, unsafe { word_from(word, len) })
    else {
        return 0;
    };
    guarded(0, || {
        speller.shared.add_word(word);
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Slovak tests need `harper-sk.wasm` in `HARPER_SONNET_PLUGIN_DIR`
    // (or the default plugin directory); without it they are skipped.
    fn ready(code: &str) -> Option<Arc<Shared>> {
        let shared = Shared::get_or_start(code)?;
        shared.verdict("x");
        assert!(shared.is_ready(), "{code} did not load");
        Some(shared)
    }

    #[test]
    fn codes_map_to_targets() {
        assert_eq!(
            Target::parse("en_GB"),
            Some(Target::English(Dialect::British))
        );
        assert_eq!(
            Target::parse("en"),
            Some(Target::English(Dialect::American))
        );
        assert_eq!(
            Target::parse("de_CH.UTF-8"),
            Some(Target::Plugin {
                id: "de".into(),
                tag: "de-CH".into()
            })
        );
        assert_eq!(Target::parse(""), None);
        assert_eq!(Target::parse("../x"), None);
    }

    #[test]
    fn user_dictionary_names_follow_harper_ls() {
        let base = std::env::var_os("HARPER_SONNET_USER_DICT");
        if base.is_some() {
            return;
        }
        let en = user_dict_path("en").unwrap();
        let sk = user_dict_path("sk").unwrap();
        assert!(en.ends_with("harper-ls/dictionary.txt"), "{en:?}");
        assert!(sk.ends_with("harper-ls/dictionary-sk.txt"), "{sk:?}");
    }

    #[test]
    fn language_without_plugin_gives_none() {
        assert!(Shared::get_or_start("xx_XX").is_none());
    }

    #[test]
    fn english() {
        let en = ready("en_US").expect("English is in the core");
        assert_eq!(en.verdict("house"), Some(None));
        assert!(en.verdict("hous").unwrap().is_some());
        let suggestions = en.verdict("recieve").unwrap().expect("misspelled");
        assert!(
            suggestions.iter().any(|s| s == "receive"),
            "{suggestions:?}"
        );
    }

    #[test]
    fn slovak_correct_and_misspelled() {
        let Some(sk) = ready("sk_SK") else {
            eprintln!("no harper-sk.wasm, skipped");
            return;
        };
        assert_eq!(sk.verdict("nezávisle"), Some(None));
        let suggestions = sk.verdict("nezavisle").unwrap().expect("misspelled");
        assert!(
            suggestions.iter().any(|s| s == "nezávisle"),
            "{suggestions:?}"
        );
        let suggestions = sk.verdict("Nezavisle").unwrap().expect("misspelled");
        assert!(
            suggestions.iter().any(|s| s == "Nezávisle"),
            "{suggestions:?}"
        );
        assert!(sk.verdict("Qwzxyk").unwrap().is_some());
        sk.add_word("Qwzxyk");
        assert_eq!(sk.verdict("Qwzxyk"), Some(None));
    }
}
