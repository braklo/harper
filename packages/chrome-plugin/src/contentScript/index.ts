import '@webcomponents/custom-elements';
import {
	getClosestBlockAncestor,
	isSkippedContent,
	isVisible,
	LintFramework,
	leafNodes,
	type UnpackedLint,
	unlockSkippedBlock,
} from 'lint-framework';
import isSubstack from '../isSubstack';
import isWordPress from '../isWordPress';
import ProtocolClient from '../ProtocolClient';
import transmitsNoData from '../transmitsNoData';
import { createGoogleDocsBridgeSync, isGoogleDocsPage } from './googleDocs';
import { startLanguageBadge } from './languageBadge';
import { textAtCursor } from './textAtCursor';

if (isWordPress() || isSubstack()) {
	ProtocolClient.setDomainEnabled(window.location.hostname, true, false);
}

// A package that declares it transmits no data offers no ratings and reports no actions.
const analytics = transmitsNoData() ? null : __SUGGESTION_FEEDBACK__;

const fw = new LintFramework(
	(text, domain, options) => ProtocolClient.lint(text, domain, options),
	{
		ignoreLint: (hash) => ProtocolClient.ignoreHash(hash),
		getActivationKey: () => ProtocolClient.getActivationKey(),
		getHotkey: () => ProtocolClient.getHotkey(),
		getDelay: () => ProtocolClient.getDelay(),
		openOptions: () => ProtocolClient.openOptions(),
		addToUserDictionary: (words) => ProtocolClient.addToUserDictionary(words),
		reportError: transmitsNoData()
			? undefined
			: (lint: UnpackedLint, ruleId: string) =>
					ProtocolClient.openReportError(lintContext(lint), ruleId, ''),
		feedback:
			analytics && analytics.starRatingOdds > 0
				? {
						starRatingOdds: analytics.starRatingOdds,
						contextForLint: analytics.includeContext ? lintContext : undefined,
						submit: ProtocolClient.submitSuggestionFeedback,
					}
				: undefined,
		submitSuggestionAction: analytics?.suggestionActionsEnabled
			? (ruleId, action, lint) =>
					ProtocolClient.submitSuggestionAction(
						ruleId,
						action,
						analytics.includeContext ? lintContext(lint) : undefined,
					)
			: undefined,
		setRuleEnabled: async (ruleId, enabled, contextHash) => {
			await ProtocolClient.setRuleEnabled(ruleId, enabled, contextHash);
			fw.update();
		},
	},
);

// Read once at startup; changes to this preference require a page reload.
ProtocolClient.getOpenSuggestionsOnHover()
	.then((enabled) => fw.setOpenSuggestionsOnHover(enabled))
	.catch((error) => console.error('Failed to load suggestion hover setting:', error));

const syncGoogleDocsBridge = createGoogleDocsBridgeSync(fw);

/** Stored settings that change which lints the background returns for the same text. */
const LINT_SETTING_KEYS = [
	'dialect',
	'ignoredLints',
	'isolateEnglish',
	'autoLanguage',
	'language',
	'lintConfig',
	'otherLanguageText',
	'userDictionary',
	'weirpacks',
];

/** A language plugin keeps its own copy of some settings under `<name>:<language>`. */
function isLintSettingKey(key: string): boolean {
	return LINT_SETTING_KEYS.includes(key.split(':')[0]);
}

// Settings are usually changed on the options page, which clears its own lint cache, not this one.
// Without this, unchanged text here would keep its old lints until the cache entry expires.
chrome.storage.onChanged.addListener((changes, areaName) => {
	if (areaName === 'local' && Object.keys(changes).some(isLintSettingKey)) {
		ProtocolClient.clearLintCache();
		fw.update();
	}
});

if (!isGoogleDocsPage()) {
	startLanguageBadge(
		async (field) => {
			const { language, auto, installed } = await ProtocolClient.getLanguage();
			// With English only there is no choice to show.
			if (installed.length === 0) {
				return { code: '', label: '', auto: false };
			}
			let shown = language;
			if (auto && field != null) {
				const { text, cursor } = textAtCursor(field);
				if (text.trim() !== '') {
					shown = await ProtocolClient.detectLanguage(text, cursor);
				}
			}
			const name =
				shown === 'en' ? 'English' : (installed.find((p) => p.id === shown)?.name ?? shown);
			return {
				// The mark tells a detected language from a set one.
				code: auto ? `${shown.toUpperCase()}·A` : shown.toUpperCase(),
				label: auto ? `${name} (automatic)` : name,
				auto,
			};
		},
		// Not ProtocolClient.getDomainEnabled(): that also clears the lint cache, on every focus.
		async () =>
			(
				await chrome.runtime.sendMessage({
					kind: 'getDomainStatus',
					domain: window.location.hostname,
				})
			).enabled,
	);
}

/** Use the flagged text and up to 15 characters on each side, as in manual lint reports. */
function lintContext({ source, span: { start, end } }: UnpackedLint): string {
	const normalizedStart = Math.max(0, Math.min(start, source.length));
	const normalizedEnd = Math.max(normalizedStart, Math.min(end, source.length));
	const contextStart = Math.max(0, normalizedStart - 15);
	const contextEnd = Math.min(source.length, normalizedEnd + 15);

	return source.slice(contextStart, contextEnd);
}

// Firefox suspends an idle event page after 30 seconds. One ping every 20 seconds from the top
// frame of each tab keeps it alive; pinging from every frame on every tick costs real CPU on pages
// with many iframes.
const KEEP_ALIVE_INTERVAL_MS = 20_000;
let lastKeepAlive = 0;

const keepAliveCallback = () => {
	if (window === window.top && Date.now() - lastKeepAlive >= KEEP_ALIVE_INTERVAL_MS) {
		lastKeepAlive = Date.now();
		ProtocolClient.keepAlive().catch(() => {});
	}
	void syncGoogleDocsBridge();

	setTimeout(keepAliveCallback, 400);
};

keepAliveCallback();

/**
 * Returns the reasons Harper should skip this textarea while scanning for targets.
 * An empty array means the textarea is eligible to be added.
 */
function getTextareaReasons(element: HTMLTextAreaElement, requireVisible: boolean): string[] {
	const reasons = [];

	if (requireVisible && !isVisible(element)) {
		reasons.push('not-visible');
	}

	if (element.getAttribute('data-enable-grammarly') === 'false') {
		reasons.push('grammarly-disabled');
	}

	if (element.disabled) {
		reasons.push('disabled');
	}

	if (element.readOnly) {
		reasons.push('readonly');
	}

	return reasons;
}

function maybeAddTextareaTarget(element: HTMLTextAreaElement, requireVisible: boolean) {
	const reasons = getTextareaReasons(element, requireVisible);
	if (reasons.length > 0) {
		return;
	}

	fw.addTarget(element);
}

function scan() {
	void syncGoogleDocsBridge();

	if (isGoogleDocsPage()) {
		return;
	}

	document.querySelectorAll<HTMLTextAreaElement>('textarea').forEach((element) => {
		maybeAddTextareaTarget(element, true);
	});

	// `spellcheck` reflects the effective state: an explicit attribute, an inherited one, or
	// the browser default for single-line fields (e.g. Firefox's `layout.spellcheckDefault`).
	document.querySelectorAll<HTMLInputElement>('input').forEach((element) => {
		if (element.type !== 'text' || !element.spellcheck) {
			return;
		}

		if (element.disabled || element.readOnly) {
			return;
		}

		fw.addTarget(element);
	});

	document
		.querySelectorAll('[data-testid="gutenberg-editor"], .block-editor-iframe__body')
		.forEach((element) => {
			const leafs = leafNodes(element);

			const seenBlockContainers = new Set<Element>();

			for (const leaf of leafs) {
				const blockContainer = getClosestBlockAncestor(leaf, element);

				if (!blockContainer || seenBlockContainers.has(blockContainer)) {
					continue;
				}

				seenBlockContainers.add(blockContainer);

				if (!isVisible(blockContainer)) {
					continue;
				}

				fw.addTarget(blockContainer);
			}
		});

	document
		.querySelectorAll<HTMLElement>('.cm-editor .cm-content[contenteditable="true"]')
		.forEach((element) => {
			const isTypstPlayground = window.location.hostname === 'typst.app';
			const explicitlyTypst = element.getAttribute('data-language') === 'typst';

			if (!isTypstPlayground && !explicitlyTypst) {
				return;
			}

			if (element.closest('[contenteditable="false"],[disabled],[readonly]') != null) {
				return;
			}

			if (!isVisible(element)) {
				return;
			}

			element.setAttribute('data-language', 'typst');
			fw.addTarget(element);
		});

	editableRoots().forEach((element) => {
		if (element.classList.contains('cm-content') && element.closest('.cm-editor') != null) {
			return;
		}

		const isLexicalEditor = element.getAttribute('data-lexical-editor') === 'true';
		// Slack's message compose box (Quill-based) sets spellcheck="false" and provides its own
		// spelling/autocomplete UI, but otherwise behaves like a normal rich-text contenteditable
		// editor, so treat it the same way we treat Lexical editors: don't skip it purely because
		// spellcheck is disabled.
		const isQuillEditor = element.classList.contains('ql-editor');
		// Allow Gmail and Outlook compose fields even when they disable browser spellcheck.
		const isWebmail =
			window.location.hostname === 'mail.google.com' ||
			window.location.hostname === 'outlook.live.com';

		if (
			element.matches('[role="combobox"]') ||
			element.getAttribute('data-enable-grammarly') === 'false' ||
			(element.getAttribute('spellcheck') === 'false' &&
				!isWebmail &&
				!isLexicalEditor &&
				!isQuillEditor &&
				element.getAttribute('data-language') !== 'markdown')
		) {
			return;
		}

		if (element.classList.contains('ck-editor__editable')) {
			element.querySelectorAll('p').forEach((paragraph) => {
				if (paragraph.closest('[contenteditable="false"],[disabled],[readonly]') != null) {
					return;
				}

				if (!isVisible(paragraph)) {
					return;
				}

				fw.addTarget(paragraph);
			});

			return;
		}

		const leafs = leafNodes(element);

		const seenBlockContainers = new Set<Element>();

		for (const leaf of leafs) {
			// Whitespace between blocks, or a <br> between them, would make the editable root itself
			// a target, and every lint in its blocks would then be found and drawn twice.
			if (!leaf.textContent?.trim()) {
				continue;
			}

			// Use `isContentEditable` rather than `closest('[contenteditable="false"]')`: editors
			// such as the non-iframed block editor put editable blocks inside a non-editable wrapper.
			const leafElement = leaf instanceof Element ? leaf : leaf.parentElement;
			if (
				!(leafElement instanceof HTMLElement) ||
				!leafElement.isContentEditable ||
				leafElement.closest('[disabled],[readonly]') != null ||
				isSkippedContent(leaf)
			) {
				continue;
			}

			const blockContainer = getClosestBlockAncestor(leaf, element);

			if (!blockContainer || seenBlockContainers.has(blockContainer)) {
				continue;
			}

			seenBlockContainers.add(blockContainer);

			if (!isVisible(blockContainer)) {
				continue;
			}

			fw.addTarget(blockContainer);
		}

		// An empty editor can be its own target before the host inserts paragraphs.
		// Stop linting that ancestor once all its leaves belong to closer blocks.
		if (
			!element.matches('textarea, input') &&
			!seenBlockContainers.has(element) &&
			fw.hasTarget(element)
		) {
			void fw.removeTarget(element as HTMLElement);
		}
	});
}

/**
 * Elements marked editable, and the body of a document in designMode (such as Thunderbird's
 * compose window), which is editable without any attribute. Marking that body would save the
 * attribute with the e-mail.
 */
function editableRoots(): Element[] {
	const roots = Array.from(document.querySelectorAll('[contenteditable="true"],[contenteditable]'));
	const body = document.body;
	if (document.designMode === 'on' && body != null && !roots.includes(body)) {
		roots.unshift(body);
	}
	return roots;
}

scan();
new MutationObserver(scan).observe(document.body, {
	childList: true,
	subtree: true,
});

// Quoted text is skipped (see `isSkippedContent`), but once the user edits a quoted block, check it.
document.addEventListener(
	'input',
	() => {
		const anchor = document.getSelection()?.anchorNode;
		if (anchor == null || !isSkippedContent(anchor)) {
			return;
		}

		// A designMode document (Thunderbird's compose window) is editable without the attribute.
		const host =
			(anchor instanceof Element ? anchor : anchor.parentElement)?.closest('[contenteditable]') ??
			(document.designMode === 'on' ? document.body : null);
		const block = host != null ? getClosestBlockAncestor(anchor, host) : null;
		if (block != null) {
			unlockSkippedBlock(block);
			scan();
		}
	},
	{ capture: true },
);

document.addEventListener(
	'focusin',
	(event) => {
		const target = event.target;
		if (!(target instanceof HTMLTextAreaElement)) {
			return;
		}

		maybeAddTextareaTarget(target, false);
	},
	{ capture: true },
);

setTimeout(scan, 1000);
