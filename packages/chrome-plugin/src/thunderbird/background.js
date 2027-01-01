// Thunderbird background script, loaded before the Firefox extension's own background.
// `__HARPER_CONTENT_SCRIPT__` is replaced by pack.js with the path of Harper's content script.

// Manifest content scripts never reach the compose window, so register ours as a compose script.
// The compose body is a designMode document, which the content script checks as it is: marking
// it contenteditable would save the attribute with every draft.
const files = ['__HARPER_CONTENT_SCRIPT__'];
// The strip above the message body that shows what Harper found in the subject (subject-strip.js).
const SUBJECT_STRIP = '/thunderbird-subject-strip.js';
// The label with the language at the cursor, in the corner of the message body.
const LANGUAGE_LABEL = '/thunderbird-language-label.js';

(async () => {
	try {
		if (browser.scripting?.compose) {
			await browser.scripting.compose.registerScripts([
				{ id: 'harper-compose', js: files },
				{ id: 'harper-subject-strip', js: [SUBJECT_STRIP] },
				{ id: 'harper-language-label', js: [LANGUAGE_LABEL] },
			]);
		} else {
			await browser.composeScripts.register({ js: files.map((file) => ({ file })) });
			await browser.composeScripts.register({ js: [{ file: SUBJECT_STRIP }] });
			await browser.composeScripts.register({ js: [{ file: LANGUAGE_LABEL }] });
		}
	} catch (e) {
		console.error('[harper] compose script registration failed', e);
	}

	// The compose window has no domain to enable Harper for (see `defaultEnable` in background/index.ts).
	const { defaultEnable } = await browser.storage.local.get('defaultEnable');
	if (defaultEnable === undefined) {
		await browser.storage.local.set({ defaultEnable: true });
	}
})();

// Thunderbird serializes the whole compose document on send, so strip what Harper added to it,
// and the contenteditable that older versions put on <body> (it comes back with their drafts).
// The body is only rewritten when there is something to remove. Drafts are saved without any
// such event, so Harper keeps its markup out of the document while no popup is open.
browser.compose.onBeforeSend.addListener((_tab, details) => {
	if (details.isPlainText || !details.body) return;

	const doc = new DOMParser().parseFromString(details.body, 'text/html');
	const junk = [
		// Harper's own elements (render boxes, notices) all have a `harper-` tag name.
		...[...doc.querySelectorAll('*')].filter((el) => el.localName.startsWith('harper-')),
		...doc.querySelectorAll('style[id^="harper-highlight-style-"]'),
		// Font Awesome injects its stylesheet into <head> when the suggestion box loads.
		...[...doc.querySelectorAll('style')].filter((s) => s.textContent.includes('--fa-font-')),
	];
	const editable = doc.body?.hasAttribute('contenteditable');
	if (junk.length === 0 && !editable) return;

	for (const el of junk) el.remove();
	doc.body?.removeAttribute('contenteditable');
	return { details: { body: `<!DOCTYPE html>\n${doc.documentElement.outerHTML}` } };
});

// Mirror the main toolbar button onto the compose window's button, so the badge and title the
// extension sets (e.g. the active language) are visible while writing. They are copied on start
// and whenever the stored dialect or language changes, after the extension has had time to update
// its button (a language plugin can take several seconds to load).
async function mirrorActionToCompose() {
	if (!browser.composeAction || !browser.action) return;
	try {
		const [text, title, color] = await Promise.all([
			browser.action.getBadgeText({}),
			browser.action.getTitle({}),
			browser.action.getBadgeBackgroundColor({}),
		]);
		await browser.composeAction.setBadgeText({ text });
		await browser.composeAction.setTitle({ title });
		await browser.composeAction.setBadgeBackgroundColor({ color });
	} catch (e) {
		console.error('[harper] could not mirror the toolbar button', e);
	}
}

function mirrorSoon() {
	for (const delay of [300, 1500, 4000, 10000]) setTimeout(mirrorActionToCompose, delay);
}

mirrorSoon();
browser.storage.onChanged.addListener((changes, area) => {
	if (area === 'local' && (changes.dialect || changes.language || changes.autoLanguage)) {
		mirrorSoon();
	}
});

// Settings link in the popup (see popup.js): open the settings page as a tab in a main window,
// which also works when the popup belongs to a compose window. The popup asks through a port, which
// the extension's own background script does not listen to.
browser.runtime.onConnect.addListener((port) => {
	if (port.name !== 'thunderbirdOpenOptions') return;
	openOptionsInMainWindow()
		.catch((e) => console.error('[harper] could not open the settings', e))
		.finally(() => port.postMessage('done'));
});

async function openOptionsInMainWindow() {
	const manifest = browser.runtime.getManifest();
	const page = manifest.options_ui?.page ?? manifest.options_page;
	const [win] = await browser.windows.getAll({ windowTypes: ['normal'] });
	if (!win || !page) {
		await browser.runtime.openOptionsPage();
		return;
	}
	// A second click on Settings shows the settings tab that is already open.
	const url = browser.runtime.getURL(page);
	const [open] = await browser.tabs.query({ url });
	if (open) {
		await browser.tabs.update(open.id, { active: true });
		await browser.windows.update(open.windowId, { focused: true });
		return;
	}
	await browser.tabs.create({ windowId: win.id, url });
	await browser.windows.update(win.id, { focused: true });
}

// The subject line. Compose scripts run only in the document of the message body, so the subject
// field is out of Harper's reach there. While a compose window is open, read its subject every
// SUBJECT_POLL_MS, lint it when it changes and send the findings to the strip above the message body
// (subject-strip.js), which lists them, names the subject's language and can write a suggestion back.
// The compose window's button keeps showing the chosen language.
//
// The linter answers runtime messages in the extension's own background script, and a page does not
// receive its own runtime messages, so the requests go through a hidden extension page
// (thunderbird-lint-relay.html) inside this one.
const SUBJECT_POLL_MS = 2000;
const subjects = new Map(); // compose tab id -> { subject, findings }
let subjectTimer = null;
let relay = null;

function lintRelay() {
	relay ??= new Promise((resolve, reject) => {
		const frame = document.createElement('iframe');
		frame.src = browser.runtime.getURL('thunderbird-lint-relay.html');
		frame.addEventListener('load', () => resolve(frame.contentWindow), { once: true });
		frame.addEventListener('error', reject, { once: true });
		document.body.append(frame);
	});
	return relay;
}

async function lintSubject(subject) {
	if (subject.trim() === '') return { findings: [], unchecked: false, language: '' };
	const win = await lintRelay();
	const response = await win.harperLintText(subject);
	const { subjectFindings, subjectUnchecked, subjectLanguage } = globalThis.harperSubject;
	const known = await win.harperSend({ kind: 'getLanguage' });
	const detected = known.auto
		? (await win.harperSend({ kind: 'detectLanguage', text: subject, cursor: subject.length }))
				.language
		: known.language;
	return {
		findings: subjectFindings(response?.lints),
		unchecked: subjectUnchecked(response?.lints),
		language: subjectLanguage(known, detected),
	};
}

// Compose tab id -> ports of its strips (one per compose document).
const strips = new Map();

function showSubjectFindings(tabId, entry) {
	for (const port of strips.get(tabId) ?? []) {
		port.postMessage({ kind: 'subject', ...entry });
	}
}

async function checkSubject(tabId, force = false) {
	const { subject = '' } = await browser.compose.getComposeDetails(tabId);
	const known = subjects.get(tabId);
	if (!force && known?.subject === subject) return known;
	const entry = { subject, ...(await lintSubject(subject)) };
	subjects.set(tabId, entry);
	showSubjectFindings(tabId, entry);
	return entry;
}

async function pollSubjects() {
	subjectTimer = null;
	const tabs = await browser.tabs.query({ type: 'messageCompose' });
	for (const id of subjects.keys()) {
		if (!tabs.some((t) => t.id === id)) subjects.delete(id);
	}
	if (tabs.length === 0) return;
	for (const tab of tabs) {
		await checkSubject(tab.id).catch((e) => console.error('[harper] subject check failed', e));
	}
	subjectTimer = setTimeout(pollSubjects, SUBJECT_POLL_MS);
}

function startSubjectPolling() {
	if (subjectTimer === null) subjectTimer = setTimeout(pollSubjects, 0);
}

startSubjectPolling();
browser.tabs.onCreated.addListener((tab) => {
	if (tab.type === 'messageCompose') startSubjectPolling();
});
// A new language, dialect, dictionary or rule set: lint every subject again.
const LINT_SETTINGS =
	/^(language|autoLanguage|dialect|lintConfig|userDictionary|ignoredLints|isolateEnglish)/;
browser.storage.onChanged.addListener((changes, area) => {
	if (area !== 'local' || !Object.keys(changes).some((key) => LINT_SETTINGS.test(key))) return;
	for (const entry of subjects.values()) entry.subject = null;
});

// The strip in a compose window gets the subject's findings and applies a suggestion through a port
// (see the Settings link above for why not a runtime message).
browser.runtime.onConnect.addListener((port) => {
	if (port.name !== 'thunderbirdSubjectStrip') return;
	const tabId = port.sender?.tab?.id;
	if (tabId === undefined) return;
	if (!strips.has(tabId)) strips.set(tabId, new Set());
	strips.get(tabId).add(port);
	port.onDisconnect.addListener(() => {
		strips.get(tabId)?.delete(port);
		if (strips.get(tabId)?.size === 0) strips.delete(tabId);
	});
	startSubjectPolling();

	port.onMessage.addListener(async (msg) => {
		try {
			if (msg.kind === 'get') {
				const entry = await checkSubject(tabId);
				port.postMessage({ kind: 'subject', ...entry });
			} else if (msg.kind === 'apply') {
				const { subject } = await browser.compose.getComposeDetails(tabId);
				// The subject changed since the strip got it: show the new findings instead.
				if (subject === msg.subject) {
					const fixed = globalThis.harperSubject.applySuggestion(subject, msg.span, msg.suggestion);
					await browser.compose.setComposeDetails(tabId, { subject: fixed });
				}
				await checkSubject(tabId, true);
			}
		} catch (e) {
			console.error('[harper] subject request failed', e);
		}
	});
});
