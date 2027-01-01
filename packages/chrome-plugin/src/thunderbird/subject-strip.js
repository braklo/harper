// Thunderbird compose script: a strip across the top of the message body while Harper has findings
// for the subject line, which the background script checks (see background.js). A click on the strip
// lists the findings, and a click on a suggestion writes it into the subject.
//
// Thunderbird saves the whole compose document as the draft, automatically too, without an event to
// clean up first, so none of this is an element. The strip is the root element's ::before, its
// "Show" the root's ::after and the list the body's ::after, all drawn by one adopted stylesheet;
// clicks and hovering are worked out from the pointer position.
(() => {
	if (globalThis.__harperSubjectStrip) return;
	globalThis.__harperSubjectStrip = true;

	// harper-wasm's SuggestionKind.
	const REMOVE = 1;
	const INSERT_AFTER = 2;

	const STRIP_HEIGHT = 22;
	const ROW_HEIGHT = 22;
	const LIST_PADDING = 4;
	const LIST_RIGHT = 8;
	const LIST_MAX_WIDTH = 560;
	const MAX_ROWS = 14;
	const SUGGESTIONS_PER_FINDING = 3;

	// The language of Thunderbird's interface (ADR-0019 of the Slovak build).
	const uiLanguage = (browser.i18n?.getUILanguage?.() ?? navigator.language ?? '').toLowerCase();
	const TEXT = uiLanguage.startsWith('sk')
		? {
				title: (n) => `Harper – kontrola predmetu (${n})`,
				unchecked: 'Harper – predmet sa nekontroluje, chýba jazykový modul',
				show: 'Zobraziť ▾',
				hide: 'Skryť ▴',
				remove: (problem) => `odstrániť „${problem}“`,
				noSuggestions: 'bez návrhu',
			}
		: {
				title: (n) => `Harper – subject check (${n})`,
				unchecked: 'Harper – the subject is not checked, no language module for it',
				show: 'Show ▾',
				hide: 'Hide ▴',
				remove: (problem) => `remove “${problem}”`,
				noSuggestions: 'no suggestion',
			};

	const sheet = new CSSStyleSheet();
	document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];

	let state = { subject: '', findings: [], unchecked: false, language: '' };
	let open = false;
	let hovered = -1;
	let port = null;

	function cssString(text) {
		return `"${text.replace(/["\\]/g, '\\$&').replace(/\n/g, '\\A ')}"`;
	}

	function plainText(html) {
		return new DOMParser().parseFromString(html ?? '', 'text/html').body.textContent.trim();
	}

	function suggestionLabel(problem, suggestion) {
		if (suggestion.kind === REMOVE) return TEXT.remove(problem);
		if (suggestion.kind === INSERT_AFTER) return problem + suggestion.replacement_text;
		return suggestion.replacement_text || TEXT.remove(problem);
	}

	/**
	 * A row with the finding and its message, then one row per suggestion (at most
	 * SUGGESTIONS_PER_FINDING), which is what a click applies.
	 */
	function rows() {
		const list = [];
		for (const finding of state.findings) {
			const message = plainText(finding.message);
			const suggestions = finding.suggestions.slice(0, SUGGESTIONS_PER_FINDING);
			const none = suggestions.length === 0 ? `  ·  ${TEXT.noSuggestions}` : '';
			list.push({ text: `${finding.problem}  ·  ${message}${none}`, finding });
			for (const suggestion of suggestions) {
				const label = suggestionLabel(finding.problem, suggestion);
				list.push({ text: `      → ${label}`, finding, suggestion });
			}
		}
		return list.slice(0, MAX_ROWS);
	}

	function listBox(count) {
		const viewport = document.documentElement.clientWidth;
		const width = Math.max(0, Math.min(LIST_MAX_WIDTH, viewport - 2 * LIST_RIGHT));
		const right = viewport - LIST_RIGHT;
		return {
			left: right - width,
			right,
			top: STRIP_HEIGHT,
			bottom: STRIP_HEIGHT + 2 * LIST_PADDING + count * ROW_HEIGHT,
			width,
		};
	}

	// Light: look A of the mock-ups; on a dark message body: look F.
	const LIGHT = {
		strip: '#fdebd9',
		text: '#5a2a00',
		line: '#f0b987',
		list: '#fff',
		listText: '#15141a',
	};
	const DARK = {
		strip: '#5a2a00',
		text: '#ffd9b8',
		line: '#d04a02',
		list: '#2b2a33',
		listText: '#fbfbfe',
	};

	/**
	 * Whether the message body is dark. Thunderbird's compose window takes its colours from the
	 * message (and the composition settings), not from the system theme, so ask the body itself.
	 */
	function isDarkBody() {
		const color = getComputedStyle(document.body ?? document.documentElement).backgroundColor;
		const [r, g, b, a = 1] = (color.match(/[\d.]+/g) ?? []).map(Number);
		if (r === undefined || a === 0) return false;
		return 0.2126 * r + 0.7152 * g + 0.0722 * b < 128;
	}

	function render() {
		draw();
		// The language label in the corner of the body sits below the strip (language-label.js).
		const shown = state.findings.length > 0 || state.unchecked;
		globalThis.__harperStripHeight = shown ? STRIP_HEIGHT : 0;
		globalThis.__harperLabelRender?.();
	}

	function draw() {
		const n = state.findings.length;
		// With no findings there is nothing to list, only possibly that the subject is not checked.
		if (n === 0) {
			open = false;
			if (!state.unchecked) {
				sheet.replaceSync('');
				return;
			}
		}
		const language = state.language ? `  ·  ${state.language}` : '';
		const title = n === 0 ? TEXT.unchecked : `${TEXT.title(n)}${language}`;
		const font = 'system-ui, sans-serif';
		const c = isDarkBody() ? DARK : LIGHT;
		let css = `
			html::before {
				content: ${cssString(title)}; display: block; position: sticky; top: 0;
				z-index: 2147483646; box-sizing: border-box; height: ${STRIP_HEIGHT}px; padding: 0 12px;
				overflow: hidden; white-space: nowrap; font: 12.5px/${STRIP_HEIGHT - 1}px ${font};
				background: ${c.strip}; color: ${c.text}; border-bottom: 1px solid ${c.line}; cursor: ${n === 0 ? 'default' : 'pointer'};
				user-select: none;
			}
			html::after {
				content: ${cssString(n === 0 ? '' : open ? TEXT.hide : TEXT.show)}; position: fixed; top: 0; right: 12px;
				z-index: 2147483647; font: 12.5px/${STRIP_HEIGHT - 1}px ${font}; color: ${c.text};
				opacity: 0.75; cursor: pointer; user-select: none;
			}
		`;
		if (open) {
			const list = rows();
			const box = listBox(list.length);
			// The row under the pointer, painted as a band of the list's background.
			const band = (color) => {
				if (hovered < 0 || !list[hovered]?.suggestion) return 'none';
				const from = LIST_PADDING + hovered * ROW_HEIGHT;
				return `linear-gradient(to bottom, transparent ${from}px, ${color} ${from}px, ${color} ${from + ROW_HEIGHT}px, transparent ${from + ROW_HEIGHT}px)`;
			};
			css += `
				body::after {
					content: ${cssString(list.map((row) => row.text).join('\n'))}; position: fixed;
					top: ${box.top}px; left: ${box.left}px; width: ${box.width}px; z-index: 2147483647;
					box-sizing: border-box; padding: ${LIST_PADDING}px 10px; white-space: pre; overflow: hidden;
					font: 13px/${ROW_HEIGHT}px ${font}; color: ${c.listText}; background-color: ${c.list};
					background-image: ${band(c.strip)}; border: 1px solid ${c.line}; border-top: none;
					border-radius: 0 0 6px 6px; box-shadow: 0 4px 12px #0003; cursor: pointer; user-select: none;
					text-align: start; text-indent: 0; text-decoration: none; font-style: normal; font-weight: normal;
				}
			`;
		}
		sheet.replaceSync(css);
	}

	function inStrip(event) {
		return (
			event.clientY >= 0 &&
			event.clientY < STRIP_HEIGHT &&
			event.clientX >= 0 &&
			event.clientX < document.documentElement.clientWidth
		);
	}

	/** The index of the list row under the pointer, -1 in the list's padding, null outside the list. */
	function rowAt(event) {
		const count = rows().length;
		const box = listBox(count);
		const { clientX: x, clientY: y } = event;
		if (x < box.left || x >= box.right || y < box.top || y >= box.bottom) return null;
		const index = Math.floor((y - box.top - LIST_PADDING) / ROW_HEIGHT);
		return index >= 0 && index < count ? index : -1;
	}

	function setOpen(value) {
		open = value;
		hovered = -1;
		render();
	}

	function apply(row) {
		if (!row?.suggestion) return;
		port?.postMessage({
			kind: 'apply',
			subject: state.subject,
			span: row.finding.span,
			suggestion: row.suggestion,
		});
	}

	// Neither the strip nor the list is an element, so the editor would take their clicks as clicks
	// into the text: catch them first, and keep the caret where it is (often in the subject).
	for (const type of ['pointerdown', 'mousedown', 'mouseup', 'click', 'dblclick', 'auxclick']) {
		window.addEventListener(
			type,
			(event) => {
				if (state.findings.length === 0) return;
				const row = open ? rowAt(event) : null;
				if (!inStrip(event) && row === null) {
					if (type === 'mousedown' && open) setOpen(false);
					return;
				}
				event.preventDefault();
				event.stopImmediatePropagation();
				if (type !== 'click' || event.button !== 0) return;
				if (row === null) setOpen(!open);
				else if (row >= 0) apply(rows()[row]);
			},
			{ capture: true },
		);
	}
	window.addEventListener(
		'mousemove',
		(event) => {
			if (!open) return;
			const row = rowAt(event) ?? -1;
			if (row !== hovered) {
				hovered = row;
				render();
			}
		},
		{ capture: true, passive: true },
	);
	window.addEventListener(
		'keydown',
		(event) => {
			if (event.key === 'Escape' && open) {
				event.preventDefault();
				setOpen(false);
			}
		},
		{ capture: true },
	);
	window.addEventListener('resize', () => open && render());

	function update(msg) {
		state = {
			subject: msg.subject ?? '',
			findings: msg.findings ?? [],
			unchecked: msg.unchecked ?? false,
			language: msg.language ?? '',
		};
		hovered = -1;
		render();
	}

	function connect() {
		port = browser.runtime.connect({ name: 'thunderbirdSubjectStrip' });
		port.onMessage.addListener((msg) => {
			if (msg.kind === 'subject') update(msg);
		});
		port.onDisconnect.addListener(() => {
			port = null;
			setTimeout(connect, 1000);
		});
		port.postMessage({ kind: 'get' });
	}

	connect();
})();
