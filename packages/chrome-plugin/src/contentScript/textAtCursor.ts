/**
 * The text around the cursor of a field and the cursor's place in it (UTF-16 units): the whole
 * value of a text area or input, else the block the cursor is in.
 */
export function textAtCursor(field: HTMLElement): { text: string; cursor: number } {
	if (field instanceof HTMLTextAreaElement || field instanceof HTMLInputElement) {
		return { text: field.value, cursor: field.selectionStart ?? field.value.length };
	}

	const selection = window.getSelection();
	const node = selection?.focusNode;
	if (node == null || !field.contains(node)) {
		return { text: field.textContent ?? '', cursor: (field.textContent ?? '').length };
	}

	let block: Node = node;
	while (block !== field && !(block instanceof HTMLElement && isBlock(block))) {
		block = block.parentNode!;
	}

	const before = document.createRange();
	before.setStart(block, 0);
	before.setEnd(node, selection!.focusOffset);
	return { text: block.textContent ?? '', cursor: before.toString().length };
}

function isBlock(element: HTMLElement): boolean {
	return !getComputedStyle(element).display.startsWith('inline');
}
