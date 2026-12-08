import { beforeAll, describe, expect, test, vi } from 'vitest';
import { binary } from './binaries/binary';
import LocalLinter from './LocalLinter';
import PluginLinter, { answersTo, structureRules } from './PluginLinter';

// `just test-harperjs` builds the `echo` example plugin of harper-plugin-api into this file.
const ECHO_URL = '/test-fixtures/echo.wasm';

let bytes: ArrayBuffer;

beforeAll(async () => {
	const response = await fetch(ECHO_URL);
	if (!response.ok) {
		throw new Error(
			`${ECHO_URL} is missing. Build it with: cargo build --release -p harper-plugin-api --example echo --target wasm32-unknown-unknown`,
		);
	}
	bytes = await response.arrayBuffer();
});

describe('PluginLinter', () => {
	test('reports what the plugin is', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const info = await linter.info();
		expect(info.id).toBe('xx');
		expect(info.abi).toBe(1);
	});

	test('answers to its id, name, aliases and dialects, whatever the case', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const info = await linter.info();
		expect(info.aliases).toContain('Echolalia');
		for (const name of ['xx', 'Echo', 'echolalia', 'STD', 'Standard']) {
			expect(answersTo(info, name), name).toBe(true);
		}
		expect(answersTo(info, 'German')).toBe(false);
	});

	test('works again after the plugin crashed', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		await expect(linter.lint('panic', { language: 'plaintext' })).rejects.toThrow();
		expect((await linter.lint('teh', { language: 'plaintext' })).length).toBe(1);
	});

	test('loads from a URL', async () => {
		const linter = new PluginLinter({ plugin: ECHO_URL });
		expect((await linter.lint('teh', { language: 'plaintext' })).length).toBe(1);
	});

	test('gives lints with the methods of the built-in ones', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const [lint] = await linter.lint('Teh cat sat.', { language: 'plaintext' });

		const span = lint.span();
		span.free();
		expect(lint.span().start).toBe(0);
		expect(lint.span().end).toBe(3);
		expect(lint.get_problem_text()).toBe('Teh');
		expect(lint.lint_kind()).toBe('Spelling');
		expect(lint.message()).toContain('the');
		expect(lint.suggestion_count()).toBe(1);
		expect(lint.suggestions()[0].get_replacement_text()).toBe('the');
	});

	test('counts spans in UTF-16 units, not characters', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const text = 'Teh 😀 cat cat sat.';
		const lints = await linter.lint(text, { language: 'plaintext' });
		const repeat = lints.find((l) => l.lint_kind() === 'Repetition');

		expect(repeat?.span().start).toBe(7);
		expect(text.slice(repeat?.span().start, repeat?.span().end)).toBe('cat cat');
	});

	test('applies a suggestion', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const text = 'Teh 😀 end';
		const [lint] = await linter.lint(text, { language: 'plaintext' });
		expect(await linter.applySuggestion(text, lint, lint.suggestions()[0])).toBe('the 😀 end');
	});

	test('groups lints by rule', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const groups = await linter.organizedLints('teh cat cat', { language: 'plaintext' });
		expect(Object.keys(groups).sort()).toEqual(['Repeat', 'Teh']);
	});

	test('can switch a rule off', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		expect(await linter.getLintConfig()).toEqual({ Repeat: true, Teh: true });

		await linter.setLintConfig({ Repeat: false });
		const lints = await linter.lint('teh cat cat', { language: 'plaintext' });
		expect(lints.map((l) => l.lint_kind())).toEqual(['Spelling']);
	});

	test('asks the plugin for the dialect it was given', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		expect(await linter.getPluginDialect()).toBeNull();

		// The request is only visible on the private call.
		const call = vi.spyOn(linter as any, 'call');
		await linter.lint('teh', { language: 'plaintext' });
		expect(call).toHaveBeenLastCalledWith('lint', expect.objectContaining({ dialect: null }));

		await linter.setPluginDialect('std');
		expect(await linter.getPluginDialect()).toBe('std');
		expect(await linter.lint('teh', { language: 'plaintext' })).toHaveLength(1);
		expect(call).toHaveBeenLastCalledWith('lint', expect.objectContaining({ dialect: 'std' }));
	});

	test('takes user words', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		await linter.importWords(['teh']);
		expect(await linter.lint('teh', { language: 'plaintext' })).toHaveLength(0);
		expect(await linter.exportWords()).toEqual(['teh']);

		await linter.clearWords();
		expect(await linter.lint('teh', { language: 'plaintext' })).toHaveLength(1);
	});

	test('words of one linter do not reach another language or another instance', async () => {
		const plugin = new PluginLinter({ plugin: bytes });
		const other = new PluginLinter({ plugin: bytes });
		const english = new LocalLinter({ binary });
		await plugin.importWords(['teh']);

		expect(await plugin.lint('teh', { language: 'plaintext' })).toHaveLength(0);
		expect(await other.lint('teh', { language: 'plaintext' })).toHaveLength(1);
		expect(await english.exportWords()).not.toContain('teh');
	});

	test('can ignore a lint', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const text = 'teh cat';
		const [lint] = await linter.lint(text, { language: 'plaintext' });
		await linter.ignoreLint(text, lint);
		expect(await linter.lint(text, { language: 'plaintext' })).toHaveLength(0);

		const exported = await linter.exportIgnoredLints();
		const other = new PluginLinter({ plugin: bytes });
		await other.importIgnoredLints(exported);
		expect(await other.lint(text, { language: 'plaintext' })).toHaveLength(0);
	});

	test('refuses the ignored lints of the English linter instead of failing on them', async () => {
		const english = new LocalLinter({ binary });
		const text = 'This is an test.';
		const [lint] = await english.lint(text, { language: 'plaintext' });
		await english.ignoreLint(text, lint);

		const linter = new PluginLinter({ plugin: bytes });
		await expect(linter.importIgnoredLints(await english.exportIgnoredLints())).rejects.toThrow(
			'JSON array of hex hashes',
		);
		expect(await linter.exportIgnoredLints()).toBe('[]');
	});

	test('says how sure it is about a text', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		expect(await linter.detect('this is teh text')).toBeGreaterThan(0.5);
		expect(await linter.detect('nothing to see')).toBeNull();
	});

	test('rejects things that are not plugins', async () => {
		const notWasm = new PluginLinter({ plugin: new Uint8Array([1, 2, 3]) });
		await expect(notWasm.setup()).rejects.toThrow();

		// A valid but empty module: no Harper exports.
		const empty = new PluginLinter({
			plugin: new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]),
		});
		await expect(empty.setup()).rejects.toThrow(/missing export/);
	});
});

// A real language plugin, if one has been put here (e.g. harper-german's `harper_german.wasm`
// as `harper-de.wasm`). Tests that need it are skipped otherwise.
const GERMAN_URL = '/test-fixtures/harper-de.wasm';

describe('Several languages at once', async () => {
	const response = await fetch(GERMAN_URL).catch(() => null);
	const german = response?.ok ? await response.arrayBuffer() : null;

	test.skipIf(german == null)('each plugin lints in its own language, side by side', async () => {
		const de = new PluginLinter({ plugin: german! });
		const xx = new PluginLinter({ plugin: bytes });
		const en = new LocalLinter({ binary });

		const [deLints, xxLints, enLints] = await Promise.all([
			de.lint('Ich habe das Buch gelesent.', { language: 'plaintext' }),
			xx.lint('teh cat', { language: 'plaintext' }),
			en.lint('This is an test.', { language: 'plaintext' }),
		]);

		expect((await de.info()).id).toBe('de');
		expect(deLints.map((l) => l.get_problem_text())).toContain('gelesent');
		expect(xxLints.length).toBe(1);
		// English is not touched by the plugins.
		expect(enLints.length).toBeGreaterThan(0);
		expect(enLints.every((l) => !l.message().startsWith('»'))).toBe(true);

		expect(await de.detect('Der Hund spielt heute im Garten mit dem Ball.')).toBeGreaterThan(0.5);
		expect(await xx.detect('Der Hund spielt heute im Garten mit dem Ball.')).toBeNull();
	});
});

describe('structureRules', () => {
	const config = { A: true, B: false, C: null, D: true };
	const label = (setting: unknown) => (setting as { Group: { label: string } }).Group.label;

	test('without groups every rule stands alone', () => {
		const { settings } = structureRules(config, []);
		expect(settings).toHaveLength(4);
		expect(settings[1]).toEqual({ Bool: { name: 'B', state: false, label: null } });
	});

	test('collects rules under their group and keeps the state of each', () => {
		const { settings } = structureRules(config, [
			{ label: 'First', description: 'd', rules: ['B', 'A'] },
		]);
		expect(label(settings[0])).toBe('First');
		expect(settings[0]).toEqual({
			Group: {
				label: 'First',
				description: 'd',
				child: {
					settings: [
						{ Bool: { name: 'B', state: false, label: null } },
						{ Bool: { name: 'A', state: true, label: null } },
					],
				},
			},
		});
	});

	test('a rule that is in no group follows the groups; a default state means on', () => {
		const { settings } = structureRules(config, [{ label: 'G', description: '', rules: ['A'] }]);
		expect(settings.slice(1)).toEqual([
			{ Bool: { name: 'B', state: false, label: null } },
			{ Bool: { name: 'C', state: true, label: null } },
			{ Bool: { name: 'D', state: true, label: null } },
		]);
	});

	test('drops unknown names and empty groups; a rule in two groups stays in the first', () => {
		const { settings } = structureRules(config, [
			{ label: 'One', description: '', rules: ['A', 'Nope'] },
			{ label: 'Two', description: '', rules: ['A', 'Nope2'] },
		]);
		expect(settings.map((s) => ('Bool' in s ? s.Bool.name : label(s)))).toEqual([
			'One',
			'B',
			'C',
			'D',
		]);
	});
});

describe('PluginLinter rule groups', () => {
	test('the structured configuration follows the plugin groups', async () => {
		const linter = new PluginLinter({ plugin: bytes });
		const { settings } = await linter.getStructuredLintConfig();
		const group = settings.find((s) => 'Group' in s);
		expect(group && 'Group' in group && group.Group.label).toBe('Typos');
		// "Repeat" is in no group.
		expect(settings.some((s) => 'Bool' in s && s.Bool.name === 'Repeat')).toBe(true);
	});
});
