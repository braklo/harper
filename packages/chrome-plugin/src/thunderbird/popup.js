// Loaded into the popup before its own code. From the compose window's popup,
// runtime.openOptionsPage() has no mail tab to open the settings in, so ask the background
// script to open them in a main window instead. A port, not a runtime message: a message would
// also reach the extension's own background script, which does not know it.
const openOptionsInMainWindow = () => {
	const port = browser.runtime.connect({ name: 'thunderbirdOpenOptions' });
	port.onMessage.addListener(() => window.close());
	port.onDisconnect.addListener(() => window.close());
};

for (const api of [globalThis.chrome?.runtime, globalThis.browser?.runtime]) {
	try {
		if (api) api.openOptionsPage = openOptionsInMainWindow;
	} catch (e) {
		console.error('[harper] could not redirect openOptionsPage', e);
	}
}

// In a compose window, list what Harper found in the subject line (checked by the background script,
// see background.js) below the popup, with buttons that write a suggestion into the subject.
// Thunderbird sizes the popup when it opens and does not grow it later, so the section is in place
// (with a fixed height and its own scroll bar) before the answer from the background script comes.
async function showSubjectFindings() {
	const [tab] = await browser.tabs.query({ active: true, currentWindow: true });
	if (tab?.type !== 'messageCompose') return;

	const section = document.createElement('section');
	section.id = 'harper-subject';
	section.style.cssText =
		'box-sizing: border-box; height: 132px; overflow-y: auto; padding: 8px 12px; ' +
		'border-top: 1px solid #e5e5e5; font: 13px/1.4 sans-serif;';
	section.textContent = 'Checking the subject…';
	// Inside the popup's own frame, above its footer.
	const footer = document.querySelector('#app footer');
	if (footer) footer.before(section);
	else document.body.append(section);

	const port = browser.runtime.connect({ name: 'thunderbirdSubject' });
	port.onMessage.addListener((msg) => {
		if (msg.kind === 'subject') render(section, msg, port, tab.id);
		else section.textContent = 'The subject could not be checked.';
	});
	port.postMessage({ kind: 'get', tabId: tab.id });
}

function render(section, { subject, findings }, port, tabId) {
	section.replaceChildren();
	const heading = document.createElement('strong');
	heading.textContent = findings.length > 0 ? `Subject: ${findings.length}` : 'Subject';
	section.append(heading);

	if (!subject.trim() || findings.length === 0) {
		const status = document.createElement('div');
		status.textContent = subject.trim() ? 'No issues found.' : 'No subject yet.';
		section.append(status);
	}

	for (const finding of findings) {
		const item = document.createElement('div');
		item.style.cssText = 'margin-top: 6px;';
		const problem = document.createElement('b');
		problem.textContent = finding.problem;
		const message = document.createElement('div');
		// The linter's own message HTML, as shown in the suggestion box in the message body.
		message.innerHTML = finding.message;
		item.append(problem, message);
		for (const suggestion of finding.suggestions) {
			const button = document.createElement('button');
			button.textContent = suggestion.label;
			// The popup's stylesheet strips buttons of their look.
			button.style.cssText =
				'margin: 4px 4px 0 0; padding: 1px 8px; border: 1px solid #d4d4d4; ' +
				'border-radius: 4px; background: #fff; color: inherit; cursor: pointer;';
			button.addEventListener('click', () =>
				port.postMessage({ kind: 'apply', tabId, subject, span: finding.span, suggestion }),
			);
			item.append(button);
		}
		section.append(item);
	}
}

const start = () =>
	showSubjectFindings().catch((e) => console.error('[harper] could not show the subject', e));
// The popup's own module script mounts it before DOMContentLoaded.
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
else start();
