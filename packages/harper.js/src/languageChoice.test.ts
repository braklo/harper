import { beforeAll, describe, expect, test } from 'vitest';
import { binary } from './binaries/binary';
import LocalLinter from './LocalLinter';
import LanguageChoice, { type LanguageHost } from './languageChoice';
import PluginLinter from './PluginLinter';

// `just test-harperjs` builds the `echo` example plugin of harper-plugin-api into this file.
const ECHO_URL = '/test-fixtures/echo.wasm';

let bytes: ArrayBuffer;

beforeAll(async () => {
	bytes = await (await fetch(ECHO_URL)).arrayBuffer();
});

/** A language that knows the words of a short list, beside English. */
const SLOVAK = new Set(['dnes', 'je', 'veľmi', 'pekne', 'a', 'slnečno', 'vonku', 'idem', 'von']);

function host(): LanguageHost {
	const english = new LocalLinter({ binary });
	return {
		installed: async () => ['sk'],
		detect: async () => null,
		unknownWords: async (_language, text) => {
			const unknown: { start: number; end: number }[] = [];
			let words = 0;
			for (const match of text.matchAll(/\p{L}+/gu)) {
				words++;
				if (!SLOVAK.has(match[0].toLowerCase())) {
					unknown.push({ start: match.index, end: match.index + match[0].length });
				}
			}
			return { words, unknown };
		},
		englishUnknownWords: (text) => english.englishUnknownWords(text),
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

	test('gives a text without words no language', async () => {
		expect(await new LanguageChoice(binary, host()).languagesOf('--- 12', 'sk')).toEqual([]);
	});

	test('works the unknown words of an older plugin out from its lints', async () => {
		const linter = new PluginLinter({ plugin: bytes });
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
