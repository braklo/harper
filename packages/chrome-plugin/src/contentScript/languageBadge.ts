import { isCheckedEditor } from './skippedEditors';

/** Storage key of the option that shows the active language next to the focused text field. */
export const SHOW_LANGUAGE_BADGE_KEY = 'showLanguageBadge';

const MARGIN = 2;

/** How long after the last key or cursor move the language of the sentence is asked again. */
const TYPING_DELAY = 500;

/** How the label looks. The blue globe of a detected language is hard to see on dark grey. */
const SET_LOOK = { background: '#4b5563', color: '#ffffff', opacity: '0.75', boxShadow: 'none' };
const DETECTED_LOOK = {
	background: '#ffffff',
	color: '#374151',
	opacity: '1',
	boxShadow: '0 0 0 1px #9ca3af',
};

export interface Shown {
	code: string;
	label: string;
	/** Whether the language is detected from the text, so that it changes with what is written. */
	auto?: boolean;
}

let enabled = false;
let siteEnabled = false;
let language: Shown | null = null;
let typing: ReturnType<typeof setTimeout> | undefined;
/** Counts the requests, so that a late answer for an earlier field or text is dropped. */
let asked = 0;
let target: HTMLElement | null = null;
let host: HTMLElement | null = null;
let box: HTMLDivElement | null = null;
let frame = 0;

/**
 * Keep a small label with the active language in the top right corner of the focused text field,
 * so the language can be seen while typing, not only after switching it. An empty `code` hides
 * the label (no language plugin installed, so there is nothing to tell apart).
 */
export function startLanguageBadge(
	getLanguage: (field: HTMLElement | null) => Promise<Shown>,
	isSiteEnabled: () => Promise<boolean>,
) {
	const refreshLanguage = () => {
		const request = ++asked;
		return Promise.all([getLanguage(target), isSiteEnabled()])
			.then(([active, site]) => {
				if (request !== asked) return;
				language = active;
				siteEnabled = site;
				render();
			})
			.catch((err) => console.error('Failed to get the active language:', err));
	};

	const refreshAfterTyping = () => {
		if (!enabled || target == null) return;
		// Before the first answer it is not known whether the language is detected, and that answer
		// may be for the text as it was when asked.
		if (language != null && language.auto !== true) return;
		clearTimeout(typing);
		typing = setTimeout(refreshLanguage, TYPING_DELAY);
	};
	document.addEventListener('input', refreshAfterTyping, { capture: true });
	document.addEventListener('selectionchange', refreshAfterTyping);

	chrome.storage.local.get({ [SHOW_LANGUAGE_BADGE_KEY]: true }).then((items) => {
		enabled = items[SHOW_LANGUAGE_BADGE_KEY] !== false;
		// First the field, as its text says which language to show.
		follow(document.activeElement);
		if (enabled) {
			refreshLanguage();
		}
	});

	chrome.storage.onChanged.addListener((changes, areaName) => {
		if (areaName !== 'local') {
			return;
		}

		if (changes[SHOW_LANGUAGE_BADGE_KEY] != null) {
			enabled = changes[SHOW_LANGUAGE_BADGE_KEY].newValue !== false;
			if (enabled) {
				refreshLanguage();
			}
			render();
		}

		// Set by the options page and by the keyboard shortcut that switches the language.
		if (enabled && (changes.language != null || changes.autoLanguage != null)) {
			refreshLanguage();
		}
	});

	document.addEventListener(
		'focusin',
		(event) => {
			follow(event.target);
			// Harper may have been turned on or off for this site since the last field.
			if (enabled && target != null) {
				refreshLanguage();
			}
		},
		{ capture: true },
	);
	document.addEventListener('focusout', () => follow(null), { capture: true });
	window.addEventListener('scroll', schedule, { capture: true, passive: true });
	window.addEventListener('resize', schedule, { passive: true });
	document.addEventListener('input', schedule, { capture: true });
}

function follow(element: EventTarget | null): void {
	target = element instanceof HTMLElement && isTextField(element) ? element : null;
	render();
}

/** Whether the element is a field Harper checks; next to any other the label would mislead. */
function isTextField(element: HTMLElement): boolean {
	if (element instanceof HTMLTextAreaElement) {
		return (
			!element.disabled &&
			!element.readOnly &&
			element.getAttribute('data-enable-grammarly') !== 'false'
		);
	}

	if (element instanceof HTMLInputElement) {
		return element.type === 'text' && element.spellcheck && !element.disabled && !element.readOnly;
	}

	return isCheckedEditor(element);
}

function schedule(): void {
	if (frame === 0 && target != null) {
		frame = window.requestAnimationFrame(() => {
			frame = 0;
			render();
		});
	}
}

function render(): void {
	if (
		!enabled ||
		!siteEnabled ||
		target == null ||
		!target.isConnected ||
		language == null ||
		language.code === '' ||
		isEditableDocument()
	) {
		hide();
		return;
	}

	if (host == null || box == null || !host.isConnected) {
		create();
	}

	// Write only what changed: setting a value to itself still records a DOM mutation, and a
	// script that fills a form again on every page change (a password manager) would then loop
	// with the input events it sends.
	if (host!.getAttribute('data-language') !== language.code) {
		host!.setAttribute('data-language', language.code);
	}
	if (box!.textContent !== language.code) {
		box!.textContent = language.code;
		Object.assign(box!.style, language.auto === true ? DETECTED_LOOK : SET_LOOK);
	}
	const title = `Harper: ${language.label}`;
	if (box!.title !== title) {
		box!.title = title;
	}

	// The field's corner, kept inside the viewport for fields larger than the window.
	const rect = target.getBoundingClientRect();
	const top = Math.max(rect.top, 0) + MARGIN;
	const right = Math.min(rect.right, document.documentElement.clientWidth) - MARGIN;
	const visible = rect.bottom > top && rect.right > 0 && rect.top < window.innerHeight;

	setStyle(host!, 'display', visible ? 'block' : 'none');
	setStyle(host!, 'top', `${top}px`);
	setStyle(host!, 'left', `${right - host!.offsetWidth}px`);
}

function setStyle(element: HTMLElement, property: 'display' | 'top' | 'left', value: string): void {
	if (element.style[property] !== value) {
		element.style[property] = value;
	}
}

/**
 * Whether the whole document is being edited (Thunderbird's compose window, a rich editor in an
 * iframe). Such a document is saved as a whole, the label included even outside `<body>`, so it
 * gets no label; Thunderbird shows the language on its toolbar button instead.
 */
function isEditableDocument(): boolean {
	return document.designMode === 'on' || document.body?.isContentEditable === true;
}

function create(): void {
	host?.remove();
	host = document.createElement('harper-language-badge');
	// Outside <body>: in an editable body (e.g. an e-mail being written) it would become content.
	host.setAttribute('contenteditable', 'false');
	Object.assign(host.style, {
		// A rule of the page for `[contenteditable]` applies to the label too.
		all: 'initial',
		position: 'fixed',
		zIndex: '2147483646',
		pointerEvents: 'none',
	});
	const shadow = host.attachShadow({ mode: 'closed' });

	box = document.createElement('div');
	box.setAttribute('aria-hidden', 'true');
	Object.assign(box.style, {
		padding: '0 4px',
		borderRadius: '3px',
		font: '600 10px/16px system-ui, sans-serif',
		pointerEvents: 'none',
		whiteSpace: 'nowrap',
	});
	shadow.append(box);
	document.documentElement.append(host);
}

function hide(): void {
	host?.remove();
	host = null;
	box = null;
}
