import type { Span } from 'harper.js';
import { isBoxInScreen } from './Box';

/**
 * Turn a `NodeList` into a normal JavaScript array.
 * @param collection
 */
export function extractFromHTMLCollection(collection: HTMLCollection): Element[] {
	const elements: Element[] = [];
	for (let i = 0; i < collection.length; i++) {
		const el = collection.item(i);
		if (el) elements.push(el);
	}
	return elements;
}

/**
 * Turn a `NodeList` into a normal JavaScript array.
 * @param list
 */
export function extractFromNodeList<T extends Node>(list: NodeListOf<T>): T[] {
	const elements: T[] = [];

	for (let i = 0; i < list.length; i++) {
		const item = list[i];
		elements.push(item);
	}

	return elements;
}

export function getNodesFromQuerySelector(element: Element, query: string) {
	return extractFromNodeList(element.querySelectorAll(query));
}

/** Get a node's closest ancestor that has `display: block`. */
export function getClosestBlockAncestor(leaf: Node, root: Element): Element | null {
	let current: Node | null = leaf;

	while (current) {
		if (current instanceof Element) {
			if (getComputedStyle(current).display === 'block') {
				return current;
			}

			if (current === root) {
				break;
			}
		}

		current = current.parentNode;
	}

	return null;
}

/**
 * Walk up from `el` to the first element that is not editable, so render boxes are never inserted
 * into the edited content itself (e.g. a designMode or contenteditable `<body>`), where they would
 * be serialized with it and trigger mutation observers watching it.
 */
export function nonEditableAncestor(el: HTMLElement): HTMLElement {
	let node: HTMLElement | null = el;

	while (node?.isContentEditable) {
		node = node.parentElement;
	}

	return node ?? el.ownerDocument.documentElement;
}

/**
 * Content inside an editor that Harper leaves unchecked: widgets marked non-editable, and the
 * quoted message, forwarded message or signature in e-mail editors (Thunderbird, Gmail, Apple Mail),
 * which the user is replying to rather than writing.
 */
export const SKIPPED_CONTENT_SELECTOR = [
	'[contenteditable="false"]',
	'[disabled]',
	'[readonly]',
	'blockquote[type="cite"]',
	'.moz-cite-prefix',
	'.moz-forward-container',
	'.moz-signature',
	'.gmail_quote',
	'.gmail_signature',
].join(',');

/** {@link SKIPPED_CONTENT_SELECTOR} for an element that is itself editable. */
const EDITABLE_SKIPPED_CONTENT_SELECTOR = SKIPPED_CONTENT_SELECTOR.split(',')
	.filter((s) => s !== '[contenteditable="false"]')
	.join(',');

/** Blocks inside skipped content that the user has started editing, and so are checked again. */
const unlockedBlocks = new WeakSet<Element>();

/** Check a block inside skipped content (e.g. a quoted paragraph the user edits) from now on. */
export function unlockSkippedBlock(block: Element) {
	unlockedBlocks.add(block);
}

/** Whether `node` lies in content Harper should not check, unless the user unlocked its block. */
export function isSkippedContent(node: Node): boolean {
	const el = node instanceof Element ? node : node.parentElement;
	// A non-editable ancestor of an editable element is a wrapper (e.g. a block editor that puts
	// editable blocks inside a non-editable container), not a widget, so it does not skip it.
	const skipped = el?.closest(
		el instanceof HTMLElement && el.isContentEditable
			? EDITABLE_SKIPPED_CONTENT_SELECTOR
			: SKIPPED_CONTENT_SELECTOR,
	);

	if (el == null || skipped == null) {
		return false;
	}

	for (let n: Element | null = el; n != null; n = n.parentElement) {
		if (unlockedBlocks.has(n)) {
			return false;
		}

		if (n === skipped) {
			break;
		}
	}

	return true;
}

/**
 * Flatten a provided node, and its children into a single array.
 * @param node
 */
export function leafNodes(node: Node): Node[] {
	const out: Node[] = [];

	const children = extractFromNodeList(node.childNodes);

	if (children.length === 0) {
		return [node];
	}

	for (const child of children) {
		const sub = leafNodes(child);
		sub.forEach((v) => {
			out.push(v);
		});
	}

	return out;
}

/** Elements whose text `maskedTextParts` leaves out, with everything inside them. */
const MASKED_SELECTOR = `${SKIPPED_CONTENT_SELECTOR},style,script,title`;

/**
 * The leaves of `target` like `leafNodes`, but a masked element inside it (a quoted message, for
 * example) is returned as a single leaf, so its content is not walked.
 */
function unmaskedLeafNodes(target: Node): Node[] {
	const out: Node[] = [];

	const visit = (node: Node) => {
		if (!node.hasChildNodes() || (node !== target && isMaskedElement(node))) {
			out.push(node);
			return;
		}

		for (let child = node.firstChild; child != null; child = child.nextSibling) {
			visit(child);
		}
	};
	visit(target);

	return out;
}

function isMaskedElement(node: Node): node is Element {
	return node instanceof Element && node.matches(MASKED_SELECTOR);
}

/** Whether a target contains descendants that must not be checked (`SKIPPED_CONTENT_SELECTOR`). */
export function hasSkippedContent(target: Element): boolean {
	return target.querySelector(SKIPPED_CONTENT_SELECTOR) != null;
}

const BLOCK_TAGS = new Set([
	'ADDRESS',
	'ARTICLE',
	'ASIDE',
	'BLOCKQUOTE',
	'DD',
	'DIV',
	'DL',
	'DT',
	'FIGCAPTION',
	'FIGURE',
	'FOOTER',
	'H1',
	'H2',
	'H3',
	'H4',
	'H5',
	'H6',
	'HEADER',
	'HR',
	'LI',
	'OL',
	'P',
	'PRE',
	'SECTION',
	'TABLE',
	'TD',
	'TH',
	'TR',
	'UL',
]);

/** The nearest block-level ancestor of `node` inside `root`, or `root` itself. */
function blockOf(node: Node, root: Element): Node {
	for (let n = node.parentNode; n != null && n !== root; n = n.parentNode) {
		if (n instanceof Element && BLOCK_TAGS.has(n.tagName)) {
			return n;
		}
	}

	return root;
}

/** A piece of a target's text and the leaf node it comes from (`null` for text not in the DOM). */
export type TextPart = { node: Node | null; text: string };

/**
 * The text of a target that contains skipped content, split into parts: each leaf node with the
 * text it contributes, and a line break (`node: null`) between consecutive leaves in different
 * blocks that nothing else separates, such as a list item followed by a paragraph.
 *
 * Skipped text is left out: a skipped element contributes a line break at most, and one more when
 * it holds a `<br>`, so a long quoted message does not count against the length limit for linting.
 * Its content is not walked either, as this runs on every key press. Comments contribute
 * nothing. Every other leaf keeps its length, and `getRangeForTextSpan` walks the same parts with
 * these lengths to map offsets back to the DOM.
 *
 * The text is linted as Markdown, where a line starting with four spaces is a code block and is
 * not checked. Raw leaf text keeps the source indentation that `innerText` would collapse, so
 * whitespace at the start of a line becomes blank lines.
 */
export function maskedTextParts(target: Element): TextPart[] {
	const parts: TextPart[] = [];
	let lastChar = '\n';
	let lastBlock: Node | null = null;

	for (const leaf of unmaskedLeafNodes(target)) {
		if (isIgnoredLeaf(leaf)) {
			continue;
		}

		// Unlocked blocks inside skipped content are added as targets of their own, so they stay
		// left out here to avoid checking them twice.
		const masked = leaf !== target && isMaskedElement(leaf);
		const block = masked && BLOCK_TAGS.has(leaf.tagName) ? leaf : blockOf(leaf, target);

		if (lastBlock != null && block !== lastBlock && lastChar !== '\n') {
			parts.push({ node: null, text: '\n' });
			lastChar = '\n';
		}
		lastBlock = block;

		let text: string;

		if (masked) {
			text = lastChar !== '\n' && leaf.textContent ? '\n' : '';
			if (leaf.querySelector('br') != null) {
				text += '\n';
			}
		} else if (leaf.nodeName === 'BR') {
			text = '\n';
		} else {
			text = leaf.textContent ?? '';
			if (lastChar === '\n') {
				text = text.replace(/^\s+/, (run) => '\n'.repeat(run.length));
			}
		}

		parts.push({ node: masked ? null : leaf, text });
		if (text.length > 0) {
			lastChar = text[text.length - 1];
		}
	}

	return parts;
}

/**
 * Given an element and a Span of text inside it, compute the Range that represents the region of the DOM represented.
 * Accounts for `<br>` elements which `innerText` converts to newlines.
 * CodeMirror spans already exclude line breaks, so its placeholder `<br>` elements count as zero.
 * @param target
 * @param span
 * @param parts The current `maskedTextParts` of the target, when the caller already has them. Mapping
 * many spans without them walks the whole target once per span.
 */
export function getRangeForTextSpan(
	target: Element,
	span: Span,
	parts?: TextPart[],
): Range | null {
	// CodeMirror's text is built from its lines (see `LintFramework.getTargetText`), and its spans
	// already exclude line breaks. Everything else is built from `maskedTextParts`.
	const children: TextPart[] =
		parts == null && target.closest('.cm-editor') != null
			? leafNodes(target).map((node) => ({ node, text: codeMirrorLeafText(node) }))
			: (parts ?? maskedTextParts(target));

	const range = document.createRange();
	let traversed = 0;

	let startFound = false;

	for (const { node: child, text } of children) {
		const length = text.length;

		// Nothing before the span needs a look at the DOM.
		if (!startFound && traversed + length <= span.start) {
			traversed += length;
			continue;
		}

		if (child == null || child.nodeName === 'BR' || length === 0) {
			traversed += length;
			continue;
		}

		// The DOM can have changed since the parts were read, so keep offsets inside the node.
		const maxOffset = (child.textContent ?? '').length;

		if (traversed + length > span.start && !startFound) {
			range.setStart(child, Math.min(span.start - traversed, maxOffset));
			startFound = true;
		}

		if (startFound && traversed + length >= span.end) {
			range.setEnd(child, Math.min(span.end - traversed, maxOffset));
			return range;
		}

		traversed += length;
	}

	return null;
}

/** The text of a leaf in CodeMirror, whose spans exclude the line breaks of its lines. */
function codeMirrorLeafText(node: Node): string {
	if (node.nodeName === 'BR') {
		return (node as Element).closest('.cm-line') ? '' : '\n';
	}

	return isIgnoredLeaf(node) ? '' : (node.textContent ?? '');
}

/** Leaves that hold no visible text, such as comments, which `innerText` leaves out too. */
function isIgnoredLeaf(node: Node): boolean {
	return node.nodeType === Node.COMMENT_NODE || node.nodeType === Node.PROCESSING_INSTRUCTION_NODE;
}

const sharedRange: Range | null = typeof document !== 'undefined' ? document.createRange() : null;

/** Check if a node represents a heading (native heading tags or role="heading"). */
export function isHeading(node: Node): boolean {
	if (!(node instanceof Element)) return false;

	const tag = node.tagName.toLowerCase();
	if (/^h[1-6]$/.test(tag)) return true;

	const role = node.getAttribute('role');
	return role?.toLowerCase() === 'heading';
}

/** Check if an element is visible to the user.
 *
 * It is coarse and meant for performance improvements, not precision.*/
export function isVisible(node: Node): boolean {
	try {
		if (!node || !(node as any).ownerDocument) return false;

		if (node instanceof Element) {
			if (!node.isConnected) return false;

			// Google Docs integration uses an off-screen bridge element that is intentionally
			// hidden from users. Treat it as visible when its editor container is on-screen.
			if (node.getAttribute('data-harper-google-docs-target') === 'true') {
				const editor = node.closest('.kix-appview-editor') as HTMLElement | null;
				if (!editor) return false;
				return isBoxInScreen(editor.getBoundingClientRect());
			}

			const rect = node.getBoundingClientRect();
			if (!isBoxInScreen(rect)) return false;
			const cv = (node as any).checkVisibility;
			if (typeof cv === 'function') return cv.call(node);
			const cs = getComputedStyle(node);
			if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0') return false;
			return true;
		}

		if (!sharedRange) return false;
		const parent = (node as any).parentElement as Element | null;
		if (parent && !parent.isConnected) return false;
		sharedRange.selectNode(node);
		const rect = sharedRange.getBoundingClientRect();
		return isBoxInScreen(rect);
	} catch {
		return false;
	}
}
