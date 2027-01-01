import type { ConditionalKeys, WritableKeysOf } from 'type-fest';
import { boxesOverlap, domRectToBox } from './Box';

/** A version of the `Range` object that works for `<textarea />` and `<input />` elements. */
export default class TextFieldRange {
	field: HTMLTextAreaElement | HTMLInputElement;
	startOffset: number;
	endOffset: number;

	// Shared arena per field to avoid repeated layout work
	private static arenas: WeakMap<
		HTMLTextAreaElement | HTMLInputElement,
		{
			mirror: HTMLDivElement;
			text: Text;
			refs: number;
		}
	> = new WeakMap();

	private arena: { mirror: HTMLDivElement; text: Text; refs: number };

	/**
	 * Create a range-like object for a given text input field.
	 * @param field - A HTMLTextAreaElement or a HTMLInputElement (of type "text").
	 * @param startOffset - The starting character index.
	 * @param endOffset - The ending character index.
	 */
	constructor(
		field: HTMLTextAreaElement | HTMLInputElement,
		startOffset: number,
		endOffset: number,
	) {
		// In this case we assume the caller provided a text field
		if (!(field instanceof HTMLTextAreaElement || field instanceof HTMLInputElement)) {
			throw new Error('TextFieldRange expects an HTMLTextAreaElement or HTMLInputElement');
		}
		this.field = field;
		this.startOffset = startOffset;
		this.endOffset = endOffset;
		this.arena = TextFieldRange.ensureArena(this.field);
		this.arena.refs++;
	}

	/**
	 * Creates (or reuses) an off-screen mirror element that mimics the field's styles
	 * and positions it exactly over the field.
	 */
	private static ensureArena(field: HTMLTextAreaElement | HTMLInputElement): {
		mirror: HTMLDivElement;
		text: Text;
		refs: number;
	} {
		const existing = TextFieldRange.arenas.get(field);
		if (existing?.mirror.isConnected) return existing;
		if (existing) {
			try {
				existing.mirror.remove();
			} catch {}
			TextFieldRange.arenas.delete(field);
		}

		const mirror = document.createElement('div');
		mirror.className = 'harper-textfield-mirror';

		// Copy necessary computed styles from the field (affecting text layout)
		const computed: CSSStyleDeclaration = window.getComputedStyle(field);
		const propertiesToCopy: Array<
			ConditionalKeys<Pick<CSSStyleDeclaration, WritableKeysOf<CSSStyleDeclaration>>, string>
		> = [
			'fontFamily',
			'fontSize',
			'fontWeight',
			'fontStyle',
			'letterSpacing',
			'lineHeight',
			'textTransform',
			'textAlign',
			'direction',
			'paddingTop',
			'paddingRight',
			'paddingBottom',
			'paddingLeft',
			'borderTopWidth',
			'borderRightWidth',
			'borderBottomWidth',
			'borderLeftWidth',
			'boxSizing',
			'overflowX',
			'overflowY',
		];

		propertiesToCopy.forEach((prop) => {
			(mirror.style as any)[prop] = (computed as any)[prop];
		});

		if (field instanceof HTMLTextAreaElement) {
			mirror.style.overflowX = 'auto';
			mirror.style.overflowY = 'auto';
		}

		// Position the mirror exactly over the field.
		TextFieldRange.positionMirror(mirror, field);

		Object.assign(mirror.style, {
			boxSizing: 'border-box',
			// The border widths above only take effect with a border style. The mirror is hidden, so
			// the color does not matter.
			borderStyle: 'solid',
			whiteSpace: field.tagName.toLowerCase() === 'textarea' ? 'pre-wrap' : 'pre',
			wordWrap: 'break-word',
			visibility: 'hidden',
			position: 'absolute',
			pointerEvents: 'none',
		});

		const text = document.createTextNode('');
		mirror.appendChild(text);

		// Initialize text + scroll
		text.nodeValue = field.value;
		document.body.appendChild(mirror);
		TextFieldRange.undoTextZoom(mirror);
		mirror.scrollTop = field.scrollTop;
		mirror.scrollLeft = field.scrollLeft;

		const arena = { mirror, text, refs: 0 } as const;
		TextFieldRange.arenas.set(field, arena);
		return arena;
	}

	/**
	 * Firefox can enlarge only the text of a page. The font size and line height copied from the
	 * field already include that, and the browser enlarges them once more in the mirror, so
	 * convert them back to their size before the zoom.
	 */
	private static undoTextZoom(mirror: HTMLDivElement): void {
		const { fontSize, lineHeight } = mirror.style;
		mirror.style.fontSize = '1000px';
		const textZoom = Number.parseFloat(window.getComputedStyle(mirror).fontSize) / 1000 || 1;
		mirror.style.fontSize = `${Number.parseFloat(fontSize) / textZoom}px`;
		if (lineHeight.endsWith('px')) {
			mirror.style.lineHeight = `${Number.parseFloat(lineHeight) / textZoom}px`;
		}
	}

	/**
	 * Positions the mirror over the field and returns the factors by which the field is scaled on
	 * screen.
	 */
	private static positionMirror(
		mirror: HTMLDivElement,
		field: HTMLTextAreaElement | HTMLInputElement,
	): { scaleX: number; scaleY: number } {
		const fieldRect = field.getBoundingClientRect();
		const scrollTop = window.scrollY || document.documentElement.scrollTop;
		const scrollLeft = window.scrollX || document.documentElement.scrollLeft;

		// The copied styles are in the field's own CSS pixels, while its bounding rect is on
		// screen. Give the mirror the same effective CSS `zoom` as the field, so the browser lays
		// out its text at the same font size. Glyph widths and borders are rounded to device
		// pixels, so scaling text laid out at another size with a `transform` makes it slightly
		// wider or narrower, and lines can even wrap at a different word.
		const zoom = field.currentCSSZoom || 1;
		mirror.style.zoom = `${zoom / (document.body.currentCSSZoom || 1)}`;

		// Whatever `transform` or `scale` on an ancestor adds does not change the layout, so lay
		// the mirror out at the field's own size and scale it to match what is on screen. The
		// offset sizes are rounded to whole pixels, so a smaller difference is not a scale.
		let width = fieldRect.width / zoom;
		let height = fieldRect.height / zoom;
		const scaled =
			field.offsetWidth > 0 &&
			field.offsetHeight > 0 &&
			(Math.abs(width - field.offsetWidth) > 1 || Math.abs(height - field.offsetHeight) > 1);
		let scaleX = 1;
		let scaleY = 1;
		if (scaled) {
			scaleX = width / field.offsetWidth;
			scaleY = height / field.offsetHeight;
			width = field.offsetWidth;
			height = field.offsetHeight;
		}

		// A single-line input centers its line vertically, while the mirror (a block) puts it at
		// the top. Making the mirror's line as tall as the input's content box centers it too.
		if (field instanceof HTMLInputElement) {
			const computed = window.getComputedStyle(field);
			const contentHeight =
				height -
				Number.parseFloat(computed.paddingTop) -
				Number.parseFloat(computed.paddingBottom) -
				Number.parseFloat(computed.borderTopWidth) -
				Number.parseFloat(computed.borderBottomWidth);
			// Relative to the font size, which the browser may enlarge (see `undoTextZoom`).
			if (contentHeight > 0) {
				mirror.style.lineHeight = `${contentHeight / Number.parseFloat(computed.fontSize)}`;
			}
		}

		Object.assign(mirror.style, {
			top: `${(fieldRect.top + scrollTop) / zoom}px`,
			left: `${(fieldRect.left + scrollLeft) / zoom}px`,
			width: `${width}px`,
			height: `${height}px`,
			transform: scaled ? `scale(${scaleX}, ${scaleY})` : '',
			transformOrigin: scaled ? '0 0' : '',
		});

		return { scaleX: scaleX * zoom, scaleY: scaleY * zoom };
	}

	/**
	 * Updates the mirror's text node, scroll and position from the field and returns its scale.
	 */
	private syncMirror(): { scaleX: number; scaleY: number } {
		// Ensure text, scroll, and position reflect the current field. Write only what changed:
		// setting the same text still records a DOM mutation, and scripts on the page that react
		// to mutations (password managers refilling a form, for example) can answer with events
		// that render again, in a loop.
		const { mirror, text } = this.arena;
		if (text.nodeValue !== this.field.value) {
			text.nodeValue = this.field.value;
		}
		if (mirror.scrollTop !== this.field.scrollTop) {
			mirror.scrollTop = this.field.scrollTop;
		}
		if (mirror.scrollLeft !== this.field.scrollLeft) {
			mirror.scrollLeft = this.field.scrollLeft;
		}
		return TextFieldRange.positionMirror(this.arena.mirror, this.field);
	}

	/**
	 * Returns an array of DOMRect objects corresponding to the range's visual segments.
	 * This mimics the native Range.getClientRects() method.
	 * @returns {DOMRect[]} An array of DOMRect objects.
	 */
	getClientRects(): DOMRect[] {
		const { scaleX, scaleY } = this.syncMirror();

		const range = document.createRange();
		range.setStart(this.arena.text, this.startOffset);
		range.setEnd(this.arena.text, this.endOffset);

		// The mirror may not reach the field's scroll position: the `overflow: clip` of an `<input>`
		// does not scroll at all. Shift the text by whatever scrolling is left.
		const { mirror } = this.arena;
		const dx = (this.field.scrollLeft - mirror.scrollLeft) * scaleX;
		const dy = (this.field.scrollTop - mirror.scrollTop) * scaleY;

		let arr = Array.from(range.getClientRects()).map(
			(rect) => new DOMRect(rect.x - dx, rect.y - dy, rect.width, rect.height),
		);

		// The rects are as tall as the font. When the line is shorter than that, the last line's rects
		// end below the field, although the text is there to see. Cut them off at the bottom edge, so
		// they do not count as scrolled out of view. A single-line input has no other line to show.
		const lineHeight = Number.parseFloat(window.getComputedStyle(mirror).lineHeight) * scaleY;
		const bottom = mirror.getBoundingClientRect().bottom;
		arr = arr.map((rect) => {
			const overhang =
				this.field instanceof HTMLInputElement
					? rect.height
					: Math.max(0, (rect.height - lineHeight) / 2 || 0) + 1; // Browsers round to whole pixels
			const below = rect.bottom - bottom;
			return below > 0 && below < overhang
				? new DOMRect(rect.x, rect.y, rect.width, rect.height - below - 0.01)
				: rect;
		});

		const fieldBox = domRectToBox(this.field.getBoundingClientRect());

		// Filter out rectangles that should be hidden
		arr = arr.filter((rect) => {
			const box = domRectToBox(rect);
			return boxesOverlap(box, fieldBox);
		});

		return arr;
	}

	getBoundingClientRect(): DOMRect | null {
		this.syncMirror();
		return this.arena.mirror.getBoundingClientRect();
	}

	/**
	 * Detaches (removes) the mirror element from the document.
	 */
	detach(): void {
		// Release this handle; keep the shared mirror for reuse unless the field is gone.
		this.arena.refs = Math.max(0, this.arena.refs - 1);
		// If the field is no longer in the document, clean up the arena.
		if (!document.contains(this.field)) {
			try {
				this.arena.mirror.parentNode?.removeChild(this.arena.mirror);
			} catch {}
			TextFieldRange.arenas.delete(this.field);
		}
	}
}
