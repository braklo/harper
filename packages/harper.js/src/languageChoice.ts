/**
 * Which language a text is in, when that is left to Harper. The rules are those of
 * `harper_core::language_choice`, called through WebAssembly; this file only asks the languages
 * in the order the rules need them, as `language_of` does for native hosts.
 *
 * Positions are offsets in characters (code points), not UTF-16 units.
 */
import type { BinaryModule, SuperBinaryModule } from './BinaryModule';
import type { UnknownWords } from './PluginLinter';

export const ENGLISH = 'en';

/** What a host does with text in another language than the one the user set. */
export type OtherLanguageText = 'check' | 'skip' | 'accept-words';

/** The languages a host has. */
export interface LanguageHost {
	/** The ids of the installed language plugins. */
	installed(): Promise<string[]>;
	/** How sure a plugin is that the text is in its language, or `null` if it cannot tell. Must
	 * not make the plugin build its dictionary. */
	detect(language: string, text: string): Promise<number | null>;
	/** What a plugin's language makes of the text, or `null` if it cannot be asked. */
	unknownWords(language: string, text: string): Promise<UnknownWords | null>;
	/** What English makes of the text. */
	englishUnknownWords(text: string): Promise<{ words: number; unknown: [number, number][] }>;
}

export interface LanguageRun {
	start: number;
	end: number;
	language: string;
	/** The text is in a language that is not installed; `language` is only the best of the
	 * installed ones. */
	unexplained: boolean;
}

/** What the rules say about one piece of text. */
export interface LanguageDecision {
	language: string;
	unexplained: boolean;
}

interface Sentence {
	start: number;
	end: number;
	paragraph: number;
}

interface Evidence {
	words: number;
	unknown: number;
	only_diacritics_missing: boolean;
	diacritics_missing: number;
}

export default class LanguageChoice {
	constructor(
		private readonly binary: BinaryModule,
		private readonly host: LanguageHost,
	) {}

	private wasm() {
		return (this.binary as SuperBinaryModule).getBinaryModule();
	}

	/** What a plugin without the `unknown_words` method would have answered. `languageName` is the
	 * plugin's name for its language. */
	async unknownWordsFromLints(
		text: string,
		lints: unknown[],
		languageName: string,
	): Promise<UnknownWords> {
		const wasm = await this.wasm();
		return JSON.parse(
			wasm.language_unknown_words_from_lints(text, JSON.stringify(lints), languageName),
		);
	}

	/** What English makes of the text, as the rules take it. */
	private async english(text: string): Promise<string> {
		const counted = await this.host.englishUnknownWords(text);
		return JSON.stringify({ words: counted.words, unknown: counted.unknown.length });
	}

	/**
	 * Whether any part of the text could be in a language that is not installed, judged by English
	 * alone. It asks no plugin, so a host that checks everything in one language need not load the
	 * others to find out that there is nothing to tell apart.
	 */
	async mayBeUnexplained(text: string): Promise<boolean> {
		const wasm = await this.wasm();
		const chars = [...text];
		const sentences: Sentence[] = JSON.parse(wasm.language_sentences(text));
		const parts = sentences.map((s) => chars.slice(s.start, s.end).join(''));
		for (const paragraph of new Set(sentences.map((s) => s.paragraph))) {
			const own = sentences.filter((s) => s.paragraph === paragraph);
			if (own.length > 1) {
				parts.push(chars.slice(own[0].start, own[own.length - 1].end).join(''));
			}
		}
		for (const part of parts) {
			const english = await this.english(wasm.language_without_code(part));
			if (wasm.language_unexplained(english, '[]', false)) return true;
		}
		return false;
	}

	/** The language of one piece of text, and whether an installed language explains it at all.
	 * `surrounding` is what was decided about the text around it. */
	async decide(
		text: string,
		fallback: string,
		previous: string | null,
		surrounding: LanguageDecision | null,
	): Promise<LanguageDecision> {
		const wasm = await this.wasm();
		const installed = await this.host.installed();

		const detected: { language: string; confidence: number }[] = [];
		for (const language of installed) {
			const confidence = await this.host.detect(language, text);
			if (confidence != null) {
				detected.push({ language, confidence });
			}
		}
		const hints = JSON.stringify({
			fallback,
			previous,
			surrounding: surrounding?.language ?? null,
			detected,
		});

		const evidence: [string, Evidence][] = [];
		const ask = async (language: string): Promise<Evidence | null> => {
			if (!installed.includes(language)) return null;
			const answer = await this.host.unknownWords(language, text);
			return answer == null ? null : JSON.parse(wasm.language_evidence(JSON.stringify(answer)));
		};
		const candidates: string[] = JSON.parse(wasm.language_candidates(hints));
		for (const language of candidates) {
			const answer = await ask(language);
			if (answer != null) evidence.push([language, answer]);
		}

		const english = await this.english(text);
		const around = surrounding?.unexplained === true;
		const explained = wasm.language_explained(english, JSON.stringify(evidence));
		// Worked out before the other languages are asked: when English or a candidate accounts
		// for the text, there is no reason to load them.
		const mayBeUnexplained =
			wasm.language_unexplained(english, JSON.stringify(evidence), around) &&
			wasm.language_unexplained(
				await this.english(wasm.language_without_code(text)),
				JSON.stringify(evidence),
				around,
			);

		const others: [string, Evidence][] = [];
		if (!explained || mayBeUnexplained) {
			for (const language of installed) {
				if (language === ENGLISH || evidence.some(([asked]) => asked === language)) continue;
				const answer = await ask(language);
				if (answer == null) continue;
				others.push([language, answer]);
				// Nothing can account for the text better than a language that knows it all.
				if (answer.unknown === 0 && wasm.language_accounts_for(JSON.stringify(answer))) break;
			}
		}
		const unexplained =
			mayBeUnexplained &&
			wasm.language_unexplained(
				await this.english(wasm.language_without_code(text)),
				JSON.stringify(others),
				around,
			);
		if (!explained) {
			const best = others
				.filter(([, e]) => wasm.language_accounts_for(JSON.stringify(e)))
				.sort(([, a], [, b]) => a.unknown - b.unknown)[0];
			if (best != null) evidence.push(best);
		}

		return {
			language: wasm.language_choose(
				hints,
				wasm.language_word_count(text),
				english,
				JSON.stringify(evidence),
			),
			unexplained,
		};
	}

	/**
	 * The languages of a whole text, sentence by sentence. Each paragraph is decided first, with
	 * `previous` (the language the field had before), then each of its sentences.
	 */
	async languagesOf(
		text: string,
		fallback: string,
		previous: string | null = null,
	): Promise<LanguageRun[]> {
		const wasm = await this.wasm();
		const chars = [...text];
		const sentences: Sentence[] = JSON.parse(wasm.language_sentences(text));
		const part = (start: number, end: number) => chars.slice(start, end).join('');

		const chosen: LanguageDecision[] = [];
		for (let i = 0; i < sentences.length; ) {
			const paragraph = sentences[i].paragraph;
			let end = i + 1;
			while (end < sentences.length && sentences[end].paragraph === paragraph) end++;

			const whole = await this.decide(
				part(sentences[i].start, sentences[end - 1].end),
				fallback,
				previous,
				null,
			);
			if (end - i === 1) {
				chosen.push(whole);
			} else {
				for (const sentence of sentences.slice(i, end)) {
					chosen.push(await this.decide(part(sentence.start, sentence.end), fallback, null, whole));
				}
			}
			i = end;
		}

		return JSON.parse(
			wasm.language_runs(chars.length, JSON.stringify(sentences), JSON.stringify(chosen)),
		);
	}

	/** Whether the word at `[start, end)`, unknown to the set language, is known to another one.
	 * `others` holds the words each other language asked about the same text does not know. */
	async knownToAnother(start: number, end: number, others: [number, number][][]): Promise<boolean> {
		const wasm = await this.wasm();
		return wasm.language_known_to_another(start, end, JSON.stringify(others));
	}
}
