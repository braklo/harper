use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use harper_core::linting::Lint;
use harper_plugin_api::{
    ABI_VERSION, LintRequest, PluginConfig, PluginInfo, PluginLint, Request, Response, RuleGroup,
    UnknownWords, plugin_to_lint,
};
use serde::de::DeserializeOwned;
use wasmtime::{
    Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedFunc,
};

use crate::{Error, Result};

/// The most memory a plugin may use.
const MEMORY_LIMIT: usize = 2 << 30;
/// How long one call into a plugin may take before it is stopped (and the plugin restarted).
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(100);

/// Owns the WebAssembly engine. Cheap to share; create one per process.
pub struct PluginHost {
    engine: Engine,
}

impl PluginHost {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        // Advances the clock that `CALL_TIMEOUT` is counted in. Holds only a weak reference, so
        // it ends with the engine.
        let weak = engine.weak();
        std::thread::spawn(move || {
            while let Some(engine) = weak.upgrade() {
                engine.increment_epoch();
                drop(engine);
                std::thread::sleep(TICK);
            }
        });
        Ok(Self { engine })
    }

    pub fn load_file(&self, path: impl AsRef<Path>) -> Result<LoadedPlugin> {
        self.load_bytes(&std::fs::read(path)?)
    }

    pub fn load_bytes(&self, bytes: &[u8]) -> Result<LoadedPlugin> {
        let module = Module::new(&self.engine, bytes)?;
        LoadedPlugin::new(module)
    }

    /// Like [`Self::load_file`], but keeps the compiled module in `cache_dir`, so that the
    /// second start does not pay for compilation again.
    pub fn load_file_cached(
        &self,
        path: impl AsRef<Path>,
        cache_dir: impl AsRef<Path>,
    ) -> Result<LoadedPlugin> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)?;
        let cache = cache_dir
            .as_ref()
            .join(format!("{:016x}.cwasm", fingerprint(&self.engine, &bytes)));

        let module = if cache.exists() {
            // SAFETY: the file was produced by `Module::serialize` of this same wasmtime
            // version (the fingerprint includes the version) in a directory we own.
            unsafe { Module::deserialize_file(&self.engine, &cache) }.ok()
        } else {
            None
        };
        let module = match module {
            Some(m) => m,
            None => {
                let m = Module::new(&self.engine, &bytes)?;
                if std::fs::create_dir_all(&cache_dir).is_ok()
                    && let Ok(ser) = m.serialize()
                {
                    // Best effort; a read-only cache dir only costs speed.
                    let tmp = cache.with_extension("tmp");
                    if std::fs::write(&tmp, ser).is_ok() {
                        let _ = std::fs::rename(&tmp, &cache);
                        remove_stale_cache_files(cache_dir.as_ref(), &cache);
                    }
                }
                m
            }
        };
        LoadedPlugin::new(module)
    }
}

/// How long a compiled module nobody asked for stays in the cache.
const CACHE_KEEP: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/// Removes the compiled modules in `cache_dir` that are older than [`CACHE_KEEP`], apart from
/// `keep`. Every new version of a plugin (or of wasmtime) is a new file, so without this the
/// cache grows with each update. Best effort: a file that is in use or cannot be removed stays.
fn remove_stale_cache_files(cache_dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !path.extension().is_some_and(|e| e == "cwasm" || e == "tmp") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > CACHE_KEEP);
        if old {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn fingerprint(engine: &Engine, bytes: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    // A different wasmtime build must not reuse the cache.
    env!("CARGO_PKG_VERSION").hash(&mut h);
    engine.precompile_compatibility_hash().hash(&mut h);
    h.finish()
}

struct Guest {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    call: TypedFunc<(u32, u32), u64>,
}

impl Guest {
    fn roundtrip(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        self.store
            .set_epoch_deadline(CALL_TIMEOUT.div_duration_f64(TICK) as u64);
        let len = request.len() as u32;
        let ptr = self.alloc.call(&mut self.store, len)?;
        self.memory
            .write(&mut self.store, ptr as usize, request)
            .map_err(|e| Error::Protocol(e.to_string()))?;
        let packed = self.call.call(&mut self.store, (ptr, len))?;
        let (out_ptr, out_len) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32);

        // Copy straight out of the plugin's memory. The length comes from the plugin, so it is
        // checked against that memory before anything is allocated for it.
        let out = self
            .memory
            .data(&self.store)
            .get(out_ptr as usize..out_ptr as usize + out_len as usize)
            .ok_or_else(|| {
                Error::Protocol(format!(
                    "response of {out_len} bytes at {out_ptr} lies outside the plugin's memory"
                ))
            })?
            .to_vec();
        self.free.call(&mut self.store, (out_ptr, out_len))?;
        self.free.call(&mut self.store, (ptr, len))?;
        Ok(out)
    }
}

/// An instantiated plugin. Calls are serialized by an internal lock.
pub struct LoadedPlugin {
    info: PluginInfo,
    module: Module,
    guest: Mutex<Guest>,
}

impl LoadedPlugin {
    fn new(module: Module) -> Result<Self> {
        let (guest, info) = instantiate(&module)?;
        Ok(Self {
            info,
            module,
            guest: Mutex::new(guest),
        })
    }

    /// Runs `f` on the plugin. A trap (a panic, too much memory, a timeout) can leave its memory
    /// inconsistent, so the plugin is then started afresh for the next call.
    fn with_guest<T>(&self, f: impl FnOnce(&mut Guest) -> Result<T>) -> Result<T> {
        let mut guest = self.guest.lock().unwrap_or_else(|e| e.into_inner());
        let result = f(&mut guest);
        if matches!(result, Err(Error::Wasm(_)))
            && let Ok((fresh, _)) = instantiate(&self.module)
        {
            *guest = fresh;
        }
        result
    }

    pub fn info(&self) -> &PluginInfo {
        &self.info
    }

    fn send<T: DeserializeOwned>(&self, req: &Request) -> Result<T> {
        self.with_guest(|guest| request(guest, req))
    }

    /// Lints of `req.text`. A lint whose span does not lie within the text is dropped: hosts index
    /// the text with it, and a plugin must not be able to make them panic.
    pub fn lint(&self, req: &LintRequest) -> Result<Vec<PluginLint>> {
        let len = req.text.chars().count();
        let lints: Vec<PluginLint> = self.send(&Request::Lint(req.clone()))?;
        Ok(lints
            .into_iter()
            .filter(|lint| lint.span.0 <= lint.span.1 && lint.span.1 <= len)
            .collect())
    }

    /// [`Self::lint`], converted into the lint type the rest of Harper uses.
    pub fn lint_core(&self, req: &LintRequest) -> Result<Vec<Lint>> {
        Ok(self.lint(req)?.iter().map(plugin_to_lint).collect())
    }

    pub fn lint_descriptions(&self) -> Result<BTreeMap<String, String>> {
        self.send(&Request::LintDescriptions)
    }

    pub fn default_config(&self) -> Result<PluginConfig> {
        self.send(&Request::DefaultConfig)
    }

    /// The themes the plugin lists its rules under; empty if it has none. Plugins from before
    /// this request existed answer it with an error, which also means "none".
    pub fn rule_groups(&self) -> Vec<RuleGroup> {
        self.send(&Request::RuleGroups).unwrap_or_default()
    }

    /// The names the plugin gives its rules, by rule name; empty if it has none. Plugins from
    /// before this request existed answer it with an error, which also means "none".
    pub fn rule_labels(&self) -> BTreeMap<String, String> {
        self.send(&Request::RuleLabels).unwrap_or_default()
    }

    /// How sure the plugin is that `text` is in its language (0 to 1). The plugin is told how
    /// much of the text Harper's English dictionary knows.
    pub fn detect(&self, text: &str) -> Result<Option<f32>> {
        self.detect_with_ratio(text, english_ratio(text))
    }

    /// [`Self::detect`] with the [`english_ratio`] of `text` already known, so that asking
    /// several plugins about one text computes it once.
    pub fn detect_with_ratio(&self, text: &str, english_ratio: Option<f32>) -> Result<Option<f32>> {
        self.send(&Request::Detect {
            text: text.to_owned(),
            english_ratio,
        })
    }

    /// Which words of `text` the plugin's language does not know. A plugin that cannot say so
    /// itself (an older one) is asked to lint the text instead, and the answer is worked out
    /// from its lints.
    pub fn unknown_words(&self, text: &str, user_words: Option<&[String]>) -> Result<UnknownWords> {
        let user_words = user_words.map(<[String]>::to_vec);
        let asked = self.send::<Option<UnknownWords>>(&Request::UnknownWords {
            text: text.to_owned(),
            user_words: user_words.clone(),
        });
        match asked {
            // As with lints: a word that does not lie within the text is dropped.
            Ok(Some(mut answer)) => {
                let len = text.chars().count();
                answer.unknown.retain(|w| w.start <= w.end && w.end <= len);
                Ok(answer)
            }
            // `None`: the plugin cannot tell. `invalid request`: it is older than the method and
            // does not know it. Any other failure is a failure, not a reason to lint instead.
            Ok(None) => self.unknown_words_from_lints(text, user_words),
            Err(Error::Plugin(e)) if e.starts_with("invalid request") => {
                self.unknown_words_from_lints(text, user_words)
            }
            Err(e) => Err(e),
        }
    }

    fn unknown_words_from_lints(
        &self,
        text: &str,
        user_words: Option<Vec<String>>,
    ) -> Result<UnknownWords> {
        let mut request = LintRequest::plain(text);
        request.user_words = user_words;
        Ok(UnknownWords::from_lints(
            text,
            &self.lint(&request)?,
            &self.info.name,
        ))
    }

    /// Calls `f` with every word the plugin knows, in the plugin's order, asking for
    /// [`WORDS_PAGE`] of them at a time so that no call runs into the plugin's time or memory
    /// limits. `Ok(false)` if the plugin cannot list its words: it says so, or it is older than
    /// this request and does not know it.
    pub fn for_each_word(&self, mut f: impl FnMut(String)) -> Result<bool> {
        let mut offset = 0;
        loop {
            let page: Option<Vec<String>> = match self.send(&Request::Words {
                offset,
                limit: WORDS_PAGE,
            }) {
                Err(Error::Plugin(e)) if e.starts_with("invalid request") => return Ok(false),
                other => other?,
            };
            let Some(page) = page else {
                return Ok(false);
            };
            let len = page.len();
            page.into_iter().for_each(&mut f);
            offset += len;
            if len < WORDS_PAGE {
                return Ok(true);
            }
        }
    }
}

/// How many words [`LoadedPlugin::for_each_word`] asks a plugin for at once.
pub const WORDS_PAGE: usize = 20_000;

fn instantiate(module: &Module) -> Result<(Guest, PluginInfo)> {
    let engine = module.engine();
    let mut store = Store::new(
        engine,
        StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build(),
    );
    store.limiter(|limits| limits);
    store.set_epoch_deadline(CALL_TIMEOUT.div_duration_f64(TICK) as u64);
    let mut linker = Linker::new(engine);
    // A well-behaved plugin has no imports. Some dependencies still drag in unused
    // `wasm-bindgen` stubs; they are never called, so make them trap instead of refusing
    // the plugin. The plugin gets no access to anything either way.
    linker.define_unknown_imports_as_traps(module)?;
    let instance = linker.instantiate(&mut store, module)?;

    let version = typed::<(), u32>(&instance, &mut store, "harper_plugin_abi_version")?
        .call(&mut store, ())?;
    if version != ABI_VERSION {
        return Err(Error::AbiMismatch {
            plugin: version,
            host: ABI_VERSION,
        });
    }

    let mut guest = Guest {
        memory: instance
            .get_memory(&mut store, "memory")
            .ok_or(Error::MissingExport("memory"))?,
        alloc: typed(&instance, &mut store, "harper_alloc")?,
        free: typed(&instance, &mut store, "harper_free")?,
        call: typed(&instance, &mut store, "harper_call")?,
        store,
    };
    let info = request::<PluginInfo>(&mut guest, &Request::Info)?;
    if info.abi != ABI_VERSION {
        return Err(Error::AbiMismatch {
            plugin: info.abi,
            host: ABI_VERSION,
        });
    }
    Ok((guest, info))
}

fn typed<P: wasmtime::WasmParams, R: wasmtime::WasmResults>(
    instance: &Instance,
    store: &mut Store<StoreLimits>,
    name: &'static str,
) -> Result<TypedFunc<P, R>> {
    instance
        .get_typed_func(&mut *store, name)
        .map_err(|_| Error::MissingExport(name))
}

fn request<T: DeserializeOwned>(guest: &mut Guest, req: &Request) -> Result<T> {
    let body = serde_json::to_vec(req).map_err(|e| Error::Protocol(e.to_string()))?;
    let raw = guest.roundtrip(&body)?;
    match serde_json::from_slice::<Response<T>>(&raw) {
        Ok(Response::Ok(v)) => Ok(v),
        Ok(Response::Err(e)) => Err(Error::Plugin(e)),
        Err(e) => Err(Error::Protocol(e.to_string())),
    }
}

/// The share of the words of `text` that Harper's English dictionary knows, or `None` for a text
/// without words. Words as English prose is split into them.
pub fn english_ratio(text: &str) -> Option<f32> {
    use harper_core::parsers::{Parser, PlainEnglish};
    use harper_core::spell::{Dictionary, FstDictionary};

    let chars: Vec<char> = text.chars().collect();
    let dict = FstDictionary::curated();
    let (mut words, mut known) = (0usize, 0usize);
    for token in PlainEnglish.parse(&chars) {
        if token.kind.is_word() {
            words += 1;
            if dict.contains_word(token.get_ch(&chars)) {
                known += 1;
            }
        }
    }
    (words > 0).then(|| known as f32 / words as f32)
}
