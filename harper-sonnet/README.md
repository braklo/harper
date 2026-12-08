# harper-sonnet

Harper as a spell-checking backend ("client") for KDE Sonnet, so KWrite, KMail,
Konsole and the Qt text fields of KDE applications check spelling with the same
engine as the Harper browser extensions and `harper-ls`.

- `src/lib.rs`: Rust core with a C ABI. English (US/GB/CA/AU/IN) is checked
  by Harper's core spell checker; every other language by its language plugin
  `harper-<id>.wasm` (Slovak: `harper-sk.wasm` from `sk-spell/harper-sk`), run
  by `harper-plugin-host` (wasmtime). Plugins are read from the directory
  `harper-ls` uses, `$XDG_CONFIG_HOME/harper/plugins` (override:
  `HARPER_SONNET_PLUGIN_DIR`); the compiled module is cached in
  `$XDG_CACHE_HOME/harper/plugins`. A language loads on its first word, once
  per process. Personal words go to the `harper-ls` user dictionary
  (`~/.config/harper-ls/dictionary.txt`, `dictionary-<id>.txt` for a plugin
  language).
- `plugin/`: the C++/Qt Sonnet plugin (`sonnet_harper.so`) and a smoke test.

Sonnet only asks about single words, so this gives spelling, not grammar.

## Build

```sh
cargo build --release                      # own workspace, panic = "unwind"
cmake -S plugin -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build
t=$(mktemp -d); mkdir $t/plugins; cp harper-sk.wasm $t/plugins/
HARPER_SONNET_PLUGIN_DIR=$t/plugins XDG_CACHE_HOME=$t/cache \
  HARPER_SONNET_USER_DICT=$t/dictionary.txt ./build/plugintest "$PWD/build/sonnet_harper.so"
```

## Use

Copy `build/sonnet_harper.so` to `<dir>/kf6/sonnet/`, put `<dir>` into
`QT_PLUGIN_PATH` for the Plasma session, put the language plugins
(`harper-sk.wasm`, ...) into `~/.config/harper/plugins/`, and select the backend in
`~/.config/KDE/Sonnet.conf`:

```ini
[General]
defaultClient=Harper
```

Without that line Sonnet keeps preferring Hunspell (reliability 30 < 40).

## Caveats

- Every application that checks spelling loads its own copy of each language
  it uses (Slovak plugin about 110 MB more in KWrite, 7. 12. 2026).
- Sonnet's plugin interface changes with KDE Frameworks: KF 6.32 changed
  `SpellerPlugin::isCorrect`/`suggest` to `QStringView`, and a plugin built
  against 6.31 headers no longer loads (Sonnet silently falls back to
  Hunspell).
- `plugin/sonnet/` holds private Sonnet headers from v6.32.0; recheck them
  after a KDE Frameworks upgrade.
