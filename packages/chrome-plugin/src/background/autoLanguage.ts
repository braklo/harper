/**
 * Checking a text whose language is not simply the set one: `auto`, where each sentence is
 * checked in its own language, and the choice for text in another language than the set one.
 * The rules are Harper's (`LanguageChoice` in harper.js); this file says which linters to ask.
 */
import {
	type BinaryModule,
	ENGLISH,
	LanguageChoice,
	type LanguageHost,
	type LanguageRun,
	type Lint,
	type Linter,
	type LintOptions,
	LocalLinter,
	type OtherLanguageText,
	PluginLinter,
	type UnknownWords,
} from 'harper.js';

/** What the background gives the checking. */
export interface LinterSource {
	binary: () => BinaryModule;
	/** The ids of the installed language plugins. */
	installed: () => Promise<string[]>;
	/** The linter of a language (`en` or a plugin id), configured as the user set it. */
	linter: (language: string) => Promise<Linter>;
}

/** Lints of one linter, to be unpacked by the same linter. */
export interface LanguageLints {
	language: string;
	linter: Linter;
	lints: Record<string, Lint[]>;
}

/** A stretch of text in a language that is not installed, in UTF-16 units. */
export interface UnknownStretch {
	start: number;
	end: number;
}

export interface Checked {
	parts: LanguageLints[];
	/** Where the text is in a language that is not installed. Nothing is reported there. */
	unknown: UnknownStretch[];
}

/** The unexplained runs of `text` without the blank space around them. */
function unknownStretches(text: string, runs: LanguageRun[]): UnknownStretch[] {
	const chars = [...text];
	return runs
		.filter((run) => run.unexplained)
		.map((run) => {
			const part = chars.slice(run.start, run.end).join('');
			const start = chars.slice(0, run.start).join('').length;
			return {
				start: start + part.length - part.trimStart().length,
				end: start + part.trimEnd().length,
			};
		})
		.filter((stretch) => stretch.end > stretch.start);
}

/** Drop the lints that start where the language is not installed. */
async function outsideUnknown(
	groups: Record<string, Lint[]>,
	text: string,
	runs: LanguageRun[],
): Promise<Record<string, Lint[]>> {
	if (!runs.some((run) => run.unexplained)) return groups;
	return filterLints(groups, (lint) => {
		const position = toCharacters(text, lint.span().start);
		return !runs.some((run) => run.unexplained && position >= run.start && position < run.end);
	});
}

function choiceFor(source: LinterSource): LanguageChoice {
	const plugin = async (language: string) => {
		const linter = await source.linter(language);
		return linter instanceof PluginLinter ? linter : null;
	};

	// A sentence can be asked about twice: when looking for text in a language that is not
	// installed, and when choosing its language. An older plugin has to lint it for the answer.
	const answers = new Map<string, Promise<UnknownWords | null>>();
	const unknownWords = async (language: string, text: string) =>
		(await plugin(language))?.unknownWords(text, (...lints) =>
			choice.unknownWordsFromLints(...lints),
		) ?? null;

	const host: LanguageHost = {
		installed: source.installed,
		detect: async (language, text) => (await plugin(language))?.detect(text) ?? null,
		unknownWords: (language, text) => {
			const key = `${language}\n${text}`;
			const answer = answers.get(key) ?? unknownWords(language, text);
			answers.set(key, answer);
			return answer;
		},
		ownUnknownWords: async (language, text) =>
			(await plugin(language))?.ownUnknownWords(text) ?? null,
		englishUnknownWords: async (text) =>
			((await source.linter(ENGLISH)) as LocalLinter).englishUnknownWords(text),
	};
	const choice: LanguageChoice = new LanguageChoice(source.binary(), host);
	return choice;
}

/** The position in characters (code points) of a position in UTF-16 units. */
function toCharacters(text: string, position: number): number {
	return [...text.slice(0, position)].length;
}

function runAt(runs: LanguageRun[], position: number): LanguageRun | undefined {
	return runs.find((run) => position >= run.start && position < run.end);
}

function languageAt(runs: LanguageRun[], position: number): string | null {
	return runAt(runs, position)?.language ?? null;
}

/**
 * The language of the sentence at `cursor` (UTF-16 units), with `fallback` for short text, or
 * null when the sentence is in a language that is not installed.
 */
export async function languageAtCursor(
	source: LinterSource,
	text: string,
	cursor: number,
	fallback: string,
): Promise<string | null> {
	const runs = await choiceFor(source).languagesOf(text, fallback);
	const position = toCharacters(text, cursor);
	// A cursor at the very end of the text belongs to the last sentence.
	const run = runAt(runs, position) ?? runs.at(-1);
	if (run == null) return fallback;
	return run.unexplained ? null : run.language;
}

/** Keep the lints `keep` accepts, and drop the groups it empties. */
async function filterLints(
	groups: Record<string, Lint[]>,
	keep: (lint: Lint) => boolean | Promise<boolean>,
): Promise<Record<string, Lint[]>> {
	const out: Record<string, Lint[]> = {};
	for (const [rule, lints] of Object.entries(groups)) {
		for (const lint of lints) {
			if (await keep(lint)) {
				out[rule] = out[rule] ?? [];
				out[rule].push(lint);
			} else {
				lint.free?.();
			}
		}
	}
	return out;
}

/**
 * Lint `text` with each sentence in its own language. Every linter is given the whole text, so
 * spans and the hashes of ignored lints are those of the text, and only its lints that start in
 * a sentence of its language are kept.
 */
export async function lintAuto(
	source: LinterSource,
	text: string,
	fallback: string,
	options: LintOptions,
): Promise<Checked> {
	const runs = await choiceFor(source).languagesOf(text, fallback);
	const known = runs.filter((run) => !run.unexplained);
	const parts: LanguageLints[] = [];
	for (const language of new Set(known.map((run) => run.language))) {
		const linter = await source.linter(language);
		const lints = await filterLints(await linter.organizedLints(text, options), (lint) => {
			const position = toCharacters(text, lint.span().start);
			return languageAt(known, position) === language;
		});
		parts.push({ language, linter, lints });
	}
	return { parts, unknown: unknownStretches(text, runs) };
}

/** The runs of `text`, or none when nothing in it can be in a language that is not installed. */
async function runsIfUnexplained(
	source: LinterSource,
	text: string,
	language: string,
): Promise<LanguageRun[]> {
	try {
		const choice = choiceFor(source);
		return (await choice.mayBeUnexplained(text, language))
			? await choice.languagesOf(text, language)
			: [];
	} catch (err) {
		// The text is still checked in the set language.
		console.error('Failed to tell the language of the text:', err);
		return [];
	}
}

/** Lint `text` in the set language, doing with text in another language what the user chose. */
export async function lintFixed(
	source: LinterSource,
	text: string,
	language: string,
	other: OtherLanguageText,
	options: LintOptions,
): Promise<Checked> {
	const linter = await source.linter(language);
	let lints = await linter.organizedLints(text, options);

	if (other === 'check') {
		const runs = await runsIfUnexplained(source, text, language);
		lints = await outsideUnknown(lints, text, runs);
		return { parts: [{ language, linter, lints }], unknown: unknownStretches(text, runs) };
	}

	const choice = choiceFor(source);
	const runs = await choice.languagesOf(text, language);
	lints = await outsideUnknown(lints, text, runs);
	if (other === 'skip') {
		lints = await filterLints(
			lints,
			(lint) => languageAt(runs, toCharacters(text, lint.span().start)) === language,
		);
	} else {
		// The words each other language does not know: English always, and the languages found in
		// the text.
		const others: [number, number][][] = [];
		for (const id of new Set([ENGLISH, ...runs.map((run) => run.language)])) {
			if (id === language) continue;
			const asked = await source.linter(id);
			if (asked instanceof LocalLinter) {
				others.push((await asked.englishUnknownWords(text)).unknown);
			} else if (asked instanceof PluginLinter) {
				const answer = await asked.unknownWords(text, (...lints) =>
					choice.unknownWordsFromLints(...lints),
				);
				others.push(answer.unknown.map((word) => [word.start, word.end]));
			}
		}
		lints = await filterLints(lints, async (lint) => {
			const kind = lint.lint_kind();
			if (kind !== 'Spelling' && kind !== 'Typo') return true;
			const span = lint.span();
			return !(await choice.knownToAnother(
				toCharacters(text, span.start),
				toCharacters(text, span.end),
				others,
			));
		});
	}

	return { parts: [{ language, linter, lints }], unknown: unknownStretches(text, runs) };
}
