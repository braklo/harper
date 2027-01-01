---
title: Other Languages
description: Add languages other than English to Harper with language plugins, in every place Harper runs, and learn how to make a plugin.
---

# Other Languages

Harper checks English out of the box.
Other languages are **language plugins**: each language is a single file, `harper-<language>.wasm`, where `<language>` is the language's id, a short code such as the language's ISO 639-1 code.
Nothing else needs to be installed, and Harper itself does not change when a language is added.

The same file works everywhere Harper runs: `harper-ls` (and so Visual Studio Code, Neovim, Helix, Zed, …), `harper-cli`, Obsidian, the Chrome and Firefox extensions and `harper.js`.
Several languages can be installed side by side.

## What a Plugin Can Do

A plugin is a WebAssembly module, not native code, and Harper runs it in a sandbox.
Harper hands it no functions at all: it cannot read or write files, open network connections, read the clock or the environment, start processes or reach the editor.
It receives the text to check as JSON and answers with lints as JSON; that is everything it can do.
Harper checks the answer before using it: a lint whose position lies outside the text is dropped.
In `harper-ls` and `harper-cli` a plugin gets at most 2 GiB of memory and 30 seconds per request; a plugin that crashes or runs out of either is stopped and started afresh.
In the browser, Obsidian and `harper.js` it runs in the browser's WebAssembly sandbox with the same empty set of functions.

What a plugin can still do is give bad advice: its suggestions change your text when you apply them.
Install plugins from projects you trust, as you would any dictionary.

Harper never downloads a plugin on its own.
`harper-ls` and `harper-cli` keep the machine code compiled from a plugin in `<cache dir>/harper/plugins` and load it from there on the next start without compiling again, so that directory must only be writable by you, as your home directory is.
In Visual Studio Code, `harper.pluginDirectory` can only be set in user settings, so a workspace cannot bring its own plugins.
A build of `harper-ls` or `harper-cli` with `--no-default-features` contains no plugin support at all.

## Getting a Plugin

The [list of language plugins](./available-languages.md) says which languages there are and where each one comes from.
A plugin is published as a release of the project that makes it: a file `harper-<language>.wasm`, usually with a `.sha256` checksum next to it.
Download it from the project's releases page, or let `just language-install` do that (below).

## `harper-ls` and `harper-cli`

Both look for plugins in the same place:

| System  | Plugin directory                                |
| ------- | ----------------------------------------------- |
| Linux   | `~/.config/harper/plugins/`                     |
| macOS   | `~/Library/Application Support/harper/plugins/` |
| Windows | `%APPDATA%\harper\plugins`                      |

From a checkout of the Harper repository, with [`just`](https://github.com/casey/just) installed:

```bash
just install                        # harper-ls and harper-cli; they check English
just language-install <owner>/<repo>   # downloads the plugin from the project's latest release and installs it
just language-install <owner>/<repo> v1.2.0   # a particular release
```

`just language-install` needs `curl`, and `harper-cli` on your `PATH`.
It checks the download against the release's `.sha256` file when there is one; that catches a broken download, not a dishonest publisher.

With a plugin file at hand, `harper-cli` installs it directly.
It checks that the file is a plugin this Harper can use and names it after its language, so the file name does not matter:

```bash
harper-cli plugin install path/to/plugin.wasm   # copies it to <plugin directory>/harper-<language>.wasm
harper-cli plugin list                          # the installed plugins, their names and dialects
harper-cli plugin remove <language>             # removes harper-<language>.wasm
```

Copying the file there by hand, named `harper-<language>.wasm`, works just as well.

### `harper-ls`

With the default setting, `"language": "auto"`, `harper-ls` checks each document in the language of an installed plugin when the document (for source code: its comments) is written in that language, and in English otherwise.
A plugin added to the directory, or a new version of one, is used without restarting `harper-ls`.

A document needs about ten words before its language can be told. Until then it is checked in English, or in the language you set as `fallbackLanguage`, useful when most of what you write is in that language:

```json
{
  "harper-ls": {
    "fallbackLanguage": "<language>"
  }
}
```

To check every document in one language instead, set `language` to the plugin's id or one of the names it answers to (`harper-cli plugin list` shows them):

```json
{
  "harper-ls": {
    "language": "<language>"
  }
}
```

A plugin's dialect is chosen the same way: `"language": "Swiss"` or `"language": "de-CH"`, or `"language": "de"` together with `"dialect": "Swiss"`; `harper-cli plugin list` shows the dialects a plugin has.

`"en"` turns plugins off. `pluginDirectory` points `harper-ls` at another directory.
See the [language server settings](./language-server.md#Configuration) for the details.

### `harper-cli`

`harper-cli lint` checks English unless told otherwise:

```bash
harper-cli lint --language <language> notes.md   # in the plugin's language
harper-cli lint --language auto notes.md         # each file in the language it is written in
harper-cli lint --plugin path/to/plugin.wasm notes.md   # with a plugin that is not installed
harper-cli lint --language <language> --dialect <dialect> notes.md   # in one of the plugin's dialects
```

`harper-cli words --language <language>` lists the words a plugin knows, as `harper-cli words` does for English, if the plugin can list them.

## Obsidian

Put the plugin file, named `harper-<language>.wasm`, into the `languages` folder of Harper's plugin folder in your vault: `.obsidian/plugins/harper/languages/`.
Then reopen Harper's settings and choose the language.
Each language keeps its own dictionary and rule settings.

## Chrome and Firefox

Open the extension's options, choose the plugin file under **Add a language plugin**, then pick the language.
The extension keeps the file, so this is needed only once.
The command **Switch to the next language** cycles through English and the installed languages; give it a key under `chrome://extensions/shortcuts`.

A build of the extension for one language can carry its plugin, so it checks that language right after installation.
Build it with `HARPER_BUNDLED_PLUGINS` set to the plugin files (separated like `PATH`) and `HARPER_DEFAULT_LANGUAGE` set to the language id, for example `HARPER_BUNDLED_PLUGINS=/path/to/harper-de.wasm HARPER_DEFAULT_LANGUAGE=de just build-firefox-plugin`.
A bundled plugin is listed in the options like an added one, but it cannot be removed; a plugin the user adds for the same language replaces it.
The default language applies only to a new installation: a language the user has chosen is kept, and so is English in a profile that has used the extension before.

## `harper.js`

```js
import { PluginLinter } from 'harper.js';

// A URL, a fetch Response or the file's bytes.
const linter = new PluginLinter({ plugin: '/harper-<language>.wasm' });
const lints = await linter.lint(text);
```

## Making a Plugin for a New Language

A plugin is a Rust crate compiled to `wasm32-unknown-unknown` that implements `LanguagePlugin` from the `harper-plugin-api` crate and calls `export_plugin!`.
The plugin says which language it is (its id, a name, other names it answers to and its dialects), lints text and can tell how likely a text is to be in its language, which is what `auto` uses.
It can also sort its rules into themes (`rule_groups`), so that the settings of the Chrome extension list them under headings like the English rules; without themes the rules are listed one after the other.
It can give its rules names for those settings (`rule_labels`); a rule without one is shown under a name made from its key.
`default_config` says which rules are on and which are off until the user switches them on.
And it can hand out the words it knows (`words`), page by page, for `harper-cli words`.
It can also say which words of a text its dictionary does not know (`unknown_words`). Harper decides with that which language a text is in when several plugins are installed; for a plugin without it Harper lints the text and counts the spelling lints, which is slower. Count a word in a script your language is not written in as unknown, even if your rules leave such words alone: a language that reports no unknown words in a text is taken to know all of it.
[`harper-plugin-api/examples/echo.rs`](https://github.com/Automattic/harper/blob/master/harper-plugin-api/examples/echo.rs) is a complete, tiny plugin, and the projects in the [list of language plugins](./available-languages.md) are full ones.

For `just language-install` to find it, publish the plugin as a GitHub release with exactly one asset named `harper-<language>.wasm`, ideally with `harper-<language>.wasm.sha256` (the output of `sha256sum`) next to it.
Then add the language to the [list](./available-languages.md).
