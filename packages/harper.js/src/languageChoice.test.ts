import { beforeAll, describe, expect, test } from 'vitest';
import { binary } from './binaries/binary';
import LocalLinter from './LocalLinter';
import LanguageChoice, { type LanguageHost } from './languageChoice';
import PluginLinter, { type UnknownWords } from './PluginLinter';

// `just test-harperjs` builds the `echo` example plugin of harper-plugin-api into this file.
const ECHO_URL = '/test-fixtures/echo.wasm';

let bytes: ArrayBuffer;

beforeAll(async () => {
	bytes = await (await fetch(ECHO_URL)).arrayBuffer();
});

/** A language that knows the words of a short list, beside English. */
const SLOVAK = new Set(['dnes', 'je', 'veľmi', 'pekne', 'a', 'slnečno', 'vonku', 'idem', 'von']);

function slovakUnknownWords(text: string): UnknownWords {
	const unknown: UnknownWords['unknown'] = [];
	let words = 0;
	for (const match of text.matchAll(/\p{L}+/gu)) {
		words++;
		const word = match[0].toLowerCase();
		if (!SLOVAK.has(word)) {
			unknown.push({
				start: match.index,
				end: match.index + word.length,
				only_diacritics_missing: word === 'velmi' || word === 'slnecno',
			});
		}
	}
	return { words, unknown };
}

function host(): LanguageHost {
	const english = new LocalLinter({ binary });
	return {
		installed: async () => ['sk'],
		detect: async () => null,
		unknownWords: async (_language, text) => slovakUnknownWords(text),
		ownUnknownWords: async (_language, text) => slovakUnknownWords(text),
		englishUnknownWords: (text) => english.englishUnknownWords(text),
	};
}

/** A host that writes down what English is asked about. */
function listeningHost(): { host: LanguageHost; asked: string[] } {
	const asked: string[] = [];
	const own = host();
	return {
		asked,
		host: {
			...own,
			englishUnknownWords: (text) => {
				asked.push(text);
				return own.englishUnknownWords(text);
			},
		},
	};
}

describe('LanguageChoice', () => {
	test('decides sentence by sentence', async () => {
		const text = 'Dnes je veľmi pekne a slnečno. The weather is really nice today.';
		const runs = await new LanguageChoice(binary, host()).languagesOf(text, 'sk');
		expect(runs.map((r) => r.language)).toEqual(['sk', 'en']);
		expect([...text].slice(runs[1].start).join('')).toBe('The weather is really nice today.');
		expect(runs[1].end).toBe([...text].length);
	});

	test('tells when no installed language explains a text', async () => {
		const text = 'Dnes je veľmi pekne a slnečno. Heute ist das Wetter wirklich sehr schön.';
		const choice = new LanguageChoice(binary, host());
		const runs = await choice.languagesOf(text, 'sk');
		expect(runs.map((r) => r.unexplained)).toEqual([false, true]);
		expect([...text].slice(runs[1].start).join('')).toBe(
			'Heute ist das Wetter wirklich sehr schön.',
		);
		expect(await choice.mayBeUnexplained(text)).toBe(true);
	});

	test('does not take English with a typo or code for a foreign language', async () => {
		const choice = new LanguageChoice(binary, host());
		const text = 'Please run `cargo_x --no-dflt` in src/lib.rs and check teh result.';
		expect(await choice.mayBeUnexplained(text)).toBe(false);
	});

	test('does not ask English about text the checked language explains', async () => {
		for (const text of [
			'Dnes je veľmi pekne a slnečno.',
			'Dnes je veľmi pekne, Branislav.\n\nIdem von.',
			// Without diacritics, and unknown words spread over the text.
			'Dnes je velmi pekne a slnecno.',
			'Dnes je pekne, Branislav. Dnes idem von, Zuzana. Vonku je slnečno.',
			'Dnes je veľmi pekne a slnečno, Zuzana Nováková.',
		]) {
			const { host: listening, asked } = listeningHost();
			const choice = new LanguageChoice(binary, listening);
			expect(await choice.mayBeUnexplained(text, 'sk')).toBe(false);
			expect(asked).toEqual([]);
		}
	});

	test('asks English only about the part the checked language does not explain', async () => {
		const german = 'Heute ist das Wetter wirklich sehr schön.';
		const { host: listening, asked } = listeningHost();
		const choice = new LanguageChoice(binary, listening);
		const text = `Dnes je veľmi pekne a slnečno.\n\n${german}\n\nIdem von.`;
		expect(await choice.mayBeUnexplained(text, 'sk')).toBe(true);
		expect(asked).toEqual([german]);
	});

	test('does not take the answer of an older plugin about a text for its parts', async () => {
		// A Ukrainian one says nothing about Latin letters, unless the text has no others.
		const older: LanguageHost = {
			...host(),
			installed: async () => ['uk'],
			ownUnknownWords: async () => null,
			unknownWords: async (_language, text) =>
				/\p{Script=Cyrillic}/u.test(text) ? { words: 11, unknown: [] } : slovakUnknownWords(text),
		};
		const choice = new LanguageChoice(binary, older);
		const text = 'Сьогодні дуже гарна погода.\n\nHeute ist das Wetter wirklich sehr schön.';
		const runs = await choice.languagesOf(text, 'uk');
		expect(runs.map((run) => run.unexplained)).toEqual([false, true]);
		expect(await choice.mayBeUnexplained(text, 'uk')).toBe(true);
	});

	test('gives a text without words no language', async () => {
		expect(await new LanguageChoice(binary, host()).languagesOf('--- 12', 'sk')).toEqual([]);
	});

	test('works the unknown words of an older plugin out from its lints', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		expect(await linter.ownUnknownWords('Teh cat')).toBeNull();
		const choice = new LanguageChoice(binary, host());
		const answer = await linter.unknownWords('Teh cat', (...lints) =>
			choice.unknownWordsFromLints(...lints),
		);
		expect(answer.words).toBe(2);
	});

	test('counts text in a script the plugin leaves alone as unknown', async () => {
		const choice = new LanguageChoice(binary, host());
		const unknown = async (name: string) =>
			(await choice.unknownWordsFromLints('Heute regnet es stark.', [], name)).unknown.length;
		expect(await unknown('Українська')).toBe(4);
		expect(await unknown('Slovenčina')).toBe(0);
	});
});
