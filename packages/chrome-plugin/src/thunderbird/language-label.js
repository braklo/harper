// Thunderbird compose script: the label with the language in the top right corner of the message
// body, as Harper shows it next to a text field in the browser (contentScript/languageBadge.ts).
// An element there would be saved with the draft, so it is a pseudo-element of <body> drawn by an
// adopted stylesheet.
(() => {
	if (globalThis.__harperLanguageLabel) return;
	globalThis.__harperLanguageLabel = true;

	const DELAY = 500;
	// A plain message body separates lines with <br>, formatted mail with these.
	const BLOCKS = new Set(
		'ADDRESS ARTICLE ASIDE BLOCKQUOTE BODY CAPTION DD DIV DL DT FIGURE FOOTER H1 H2 H3 H4 H5 H6 HEADER HR LI MAIN NAV OL P PRE SECTION TABLE TBODY TD TFOOT TH THEAD TR UL'.split(
			' ',
		),
	);

	/** The text of `root` with its lines apart, and the cursor as an offset into that text. */
	function textWithCursor(root, cursorNode, cursorOffset) {
		let text = '';
		let cursor = null;
		const newLine = () => {
			if (text !== '' && !text.endsWith('\n')) text += '\n';
		};
		const walk = (node) => {
			if (node.nodeType === 3) {
				if (node === cursorNode) cursor = text.length + cursorOffset;
				text += node.data;
				return;
			}
			if (node.nodeType !== 1) return;
			if (node.nodeName === 'BR') {
				text += '\n';
				return;
			}
			if (node.nodeName === 'STYLE' || node.nodeName === 'SCRIPT') return;
			const block = BLOCKS.has(node.nodeName);
			if (block) newLine();
			const children = node.childNodes;
			for (let i = 0; i < children.length; i++) {
				if (node === cursorNode && i === cursorOffset) cursor = text.length;
				walk(children[i]);
			}
			if (node === cursorNode && cursorOffset >= children.length) cursor = text.length;
			if (block) newLine();
		};
		walk(root);
		return { text, cursor: cursor ?? text.length };
	}

	/** What the label says; `shown` is null for text no installed language plugin covers. */
	function labelText(shown, auto) {
		const code = shown === null ? '?' : shown.toUpperCase();
		return auto ? `${code} \u{1F310}` : code;
	}

	globalThis.harperTextWithCursor = textWithCursor;
	globalThis.harperLabelText = labelText;
	if (typeof document === 'undefined') return;

	const sheet = new CSSStyleSheet();
	document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];

	let code = '';
	let detecting = false;
	let timer = null;
	let asked = 0;

	function render() {
		if (code === '' || !document.hasFocus()) {
			sheet.replaceSync('');
			return;
		}
		// Below the subject strip while it is there (see subject-strip.js).
		const top = (globalThis.__harperStripHeight ?? 0) + 2;
		// On the dark background the globe of automatic detection would hardly be seen.
		const colors = detecting
			? 'background: #fff; color: #374151; box-shadow: 0 0 0 1px #9ca3af;'
			: 'background: #4b5563; color: #fff; opacity: 0.75;';
		sheet.replaceSync(`
			body::before {
				content: "${code}"; position: fixed; top: ${top}px; right: 2px; z-index: 2147483645;
				padding: 0 4px; border-radius: 3px; ${colors}
				font: normal 600 10px/16px system-ui, sans-serif; white-space: nowrap; text-indent: 0;
				letter-spacing: normal; text-transform: none; pointer-events: none; user-select: none;
			}
		`);
	}
	globalThis.__harperLabelRender = render;

	async function update() {
		const request = ++asked;
		// The option of the label next to a text field in the browser.
		const { showLanguageBadge } = await browser.storage.local.get({ showLanguageBadge: true });
		const { language, auto, installed, missing } = await browser.runtime.sendMessage({
			kind: 'getLanguage',
		});
		let shown = language;
		if (auto && document.body) {
			const selection = document.getSelection();
			const { text, cursor } = textWithCursor(
				document.body,
				selection?.focusNode,
				selection?.focusOffset ?? 0,
			);
			if (text.trim() !== '') {
				shown = (await browser.runtime.sendMessage({ kind: 'detectLanguage', text, cursor }))
					.language;
			}
		}
		if (request !== asked) return;
		// With English only there is no choice to show, and a missing module has its own sign.
		const none = showLanguageBadge === false || installed.length === 0 || missing != null;
		code = none ? '' : labelText(shown, auto);
		detecting = auto;
		render();
	}

	function schedule() {
		clearTimeout(timer);
		timer = setTimeout(
			() => update().catch((e) => console.error('[harper] could not show the language', e)),
			DELAY,
		);
	}

	document.addEventListener('selectionchange', schedule);
	document.addEventListener('input', schedule, { capture: true });
	window.addEventListener('focus', schedule);
	window.addEventListener('blur', render);
	browser.storage.onChanged.addListener((changes, area) => {
		const keys = ['language', 'autoLanguage', 'showLanguageBadge'];
		if (area === 'local' && keys.some((key) => changes[key])) schedule();
	});
	schedule();
})();
