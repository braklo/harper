/** Whether a CodeMirror editor holds a Typst document; other CodeMirror editors are not checked. */
export function holdsTypst(element: Element): boolean {
	return (
		window.location.hostname === 'typst.app' || element.getAttribute('data-language') === 'typst'
	);
}

/** Whether an editable element (other than CodeMirror) asks not to be checked. */
export function isOptedOut(element: Element): boolean {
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

	return (
		element.matches('[role="combobox"]') ||
		element.getAttribute('data-enable-grammarly') === 'false' ||
		(element.getAttribute('spellcheck') === 'false' &&
			!isWebmail &&
			!isLexicalEditor &&
			!isQuillEditor &&
			element.getAttribute('data-language') !== 'markdown')
	);
}

/** Whether the text of the editor the element belongs to is checked. */
export function isCheckedEditor(element: HTMLElement): boolean {
	const editor = element.closest('[contenteditable]');
	if (!element.isContentEditable || editor?.closest('[disabled],[readonly]') != null) {
		return false;
	}
	if (editor == null) {
		return true;
	}
	const isCodeMirror =
		editor.classList.contains('cm-content') && editor.closest('.cm-editor') != null;
	return isCodeMirror ? holdsTypst(editor) : !isOptedOut(editor);
}
