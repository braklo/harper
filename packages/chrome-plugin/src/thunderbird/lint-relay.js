// Loaded in a hidden page inside the Thunderbird background script (see background.js): runtime
// messages sent from here reach the extension's own background script, which lints the subject.
globalThis.harperSend = (message) => browser.runtime.sendMessage(message);
globalThis.harperLintText = (text) => globalThis.harperSend({ kind: 'lint', domain: '', text });
