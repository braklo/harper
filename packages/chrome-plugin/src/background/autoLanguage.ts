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

function choiceFor(source: LinterSource): LanguageChoice {
	const plugin = async (language: string) => {
		const linter = await source.linter(language);
		return linter instanceof PluginLinter ? linter : null;
	};

	const host: LanguageHost = {
		installed: source.installed,
		detect: async (language, text) => (await plugin(language))?.detect(text) ?? null,
		unknownWords: async (language, text) =>
			(await plugin(language))?.unknownWords(text, (t, lints) =>
				choice.unknownWordsFromLints(t, lints),
			) ?? null,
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

function languageAt(runs: LanguageRun[], position: number): string | null {
	return runs.find((run) => position >= run.start && position < run.end)?.language ?? null;
}

/** The language of the sentence at `cursor` (UTF-16 units), with `fallback` for short text. */
export async function languageAtCursor(
	source: LinterSource,
	text: string,
	cursor: number,
	fallback: string,
): Promise<string> {
	const runs = await choiceFor(source).languagesOf(text, fallback);
	const position = toCharacters(text, cursor);
	// A cursor at the very end of the text belongs to the last sentence.
	return languageAt(runs, position) ?? runs.at(-1)?.language ?? fallback;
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
): Promise<LanguageLints[]> {
	const runs = await choiceFor(source).languagesOf(text, fallback);
	const out: LanguageLints[] = [];
	for (const language of new Set(runs.map((run) => run.language))) {
		const linter = await source.linter(language);
		const lints = await filterLints(
			await linter.organizedLints(text, options),
			(lint) => languageAt(runs, toCharacters(text, lint.span().start)) === language,
		);
		out.push({ language, linter, lints });
	}
	return out;
}

/** Lint `text` in the set language, doing with text in another language what the user chose. */
export async function lintFixed(
	source: LinterSource,
	text: string,
	language: string,
	other: Exclude<OtherLanguageText, 'check'>,
	options: LintOptions,
): Promise<LanguageLints[]> {
	const choice = choiceFor(source);
	const runs = await choice.languagesOf(text, language);
	const linter = await source.linter(language);
	let lints = await linter.organizedLints(text, options);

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
				const answer = await asked.unknownWords(text, (t, l) => choice.unknownWordsFromLints(t, l));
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

	return [{ language, linter, lints }];
}
