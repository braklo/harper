// Helpers for checking the subject of a message being written, used by the Thunderbird background
// script (see background.js). A plain script without imports, so that it loads before the extension's
// own background and a test can run it without a build.
(() => {
	// harper-wasm's SuggestionKind.
	const REPLACE = 0;
	const REMOVE = 1;
	const INSERT_AFTER = 2;

	/** The subject with one suggestion applied to the span of its lint. */
	function applySuggestion(text, span, suggestion) {
		const before = text.slice(0, span.start);
		const after = text.slice(span.end);
		switch (suggestion.kind) {
			case REPLACE:
				return before + suggestion.replacement_text + after;
			case REMOVE:
				return before + after;
			case INSERT_AFTER:
				return text.slice(0, span.end) + suggestion.replacement_text + after;
			default:
				return text;
		}
	}

	/** How a suggestion reads in the popup. */
	function suggestionLabel(problem, suggestion) {
		switch (suggestion.kind) {
			case REPLACE:
				return suggestion.replacement_text;
			case REMOVE:
				return `Remove “${problem}”`;
			case INSERT_AFTER:
				return `${problem}${suggestion.replacement_text}`;
			default:
				return '';
		}
	}

	/** Lints of all sources (`UnpackedLintGroups`) as one list in the order of the subject. */
	function subjectFindings(groups) {
		const findings = [];
		for (const lints of Object.values(groups ?? {})) {
			for (const lint of lints) {
				// Text in a language that is not installed is not an error. The strip has no grey
				// mark to say so, so it leaves it out.
				if (lint.unknown_language) continue;
				findings.push({
					span: lint.span,
					problem: lint.problem_text,
					message: lint.message_html,
					suggestions: lint.suggestions.map((s) => ({
						...s,
						label: suggestionLabel(lint.problem_text, s),
					})),
				});
			}
		}
		findings.sort((a, b) => a.span.start - b.span.start || a.span.end - b.span.end);
		return findings;
	}

	/** Whether some of the subject is not checked, its language not being installed. */
	function subjectUnchecked(groups) {
		return Object.values(groups ?? {}).some((lints) => lints.some((l) => l.unknown_language));
	}

	/** The subject's language as the strip shows it; empty when there is no choice to show. */
	function subjectLanguage({ auto, installed, missing }, detected) {
		if (installed.length === 0 || missing != null) return '';
		// Detection answers null for text in a language no installed plugin covers.
		const code = detected === null ? '?' : detected.toUpperCase();
		return auto ? `${code} \u{1F310}` : code;
	}

	globalThis.harperSubject = {
		applySuggestion,
		subjectFindings,
		subjectUnchecked,
		subjectLanguage,
	};
})();
