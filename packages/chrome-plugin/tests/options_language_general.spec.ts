import { existsSync } from 'node:fs';
import path from 'node:path';
import type { BrowserContext, Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { getBackground, getExtensionId } from './testUtils';

// A real language plugin, e.g. harper-sk's `harper-sk.wasm`.
const PLUGIN =
	process.env.HARPER_TEST_LANGUAGE_PLUGIN ??
	path.join(import.meta.dirname, 'plugin-fixtures/harper-sk.wasm');

// A Weirpack whose own tests fail (the same as WEIRPACK_FAIL_BASE64 in harper.js's Linter.test.ts).
const FAILING_WEIRPACK = Array.from(
	Buffer.from(
		'UEsDBBQAAAAIABtOLVw9tWbJYgAAAH0AAAANAAAAbWFuaWZlc3QuanNvbi3LMQ9AMBCG4d2vuHSWhtVmNNgk5qYOF01J7zCI/07V+H1P3isDUGaXeQ2qAtUhC9Rp5pEODEyrj1boQpfpHZBtoE1++aoeKWzGLnCSzDAacuQnkJdYp8qRRc8Yi7bpVHY/UEsDBBQAAAAIABtOLVylaCfNfgAAALkAAAAVAAAAV2VpcnBhY2tUZXN0UnVsZS53ZWlyTY5RDsIwDEP/e4oo/3AHDsAnB+g6b0Rr06rJxI7PYICQf6z4WTG21qlEURqi7gohw6nALM4gvhnI76AHpLeYFupoOSYUqJ/5zY6w1KW5VCW+/JFrBk21k8NcdP7gi+hIfBVLyDkq6mpHMCDV/S/xMeQ0yYaRQ3jVv0f+mfAEUEsBAhQDFAAAAAgAG04tXD21ZsliAAAAfQAAAA0AAAAAAAAAAAAAAIABAAAAAG1hbmlmZXN0Lmpzb25QSwECFAMUAAAACAAbTi1cpWgnzX4AAAC5AAAAFQAAAAAAAAAAAAAAgAGNAAAAV2VpcnBhY2tUZXN0UnVsZS53ZWlyUEsFBgAAAAACAAIAfgAAAD4BAAAAAA==',
		'base64',
	),
);

async function addWeirpack(options: Page): Promise<{ error: string | null }> {
	return options.evaluate(
		(bytes) =>
			chrome.runtime.sendMessage({ kind: 'addWeirpack', filename: 'test.weirpack', bytes }),
		FAILING_WEIRPACK,
	);
}

async function storedLanguage(context: BrowserContext): Promise<string> {
	const background = await getBackground(context);
	return background.evaluate(
		async () => (await chrome.storage.local.get({ language: 'en' })).language,
	);
}

async function languageState(options: Page) {
	return options.evaluate(() => chrome.runtime.sendMessage({ kind: 'getLanguage' }));
}

test.describe('the General settings follow the language being checked', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(240_000);

	test('a plugin language shows its own dialects and no English-only setting', async ({
		context,
	}) => {
		const options = await context.newPage();
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.setInputFiles('#language-plugin-file', PLUGIN);
		const pluginId = await expect
			.poll(() => storedLanguage(context), { timeout: 120_000 })
			.not.toBe('en')
			.then(() => storedLanguage(context));

		const dialectSelect = options.getByRole('combobox', { name: "Selected Language's Dialect" });
		const isolate = options.getByRole('radiogroup', { name: /Ignore Non-English Text/ });

		// The plugin's dialects, as the plugin names them.
		const state = await languageState(options);
		expect(state.language).toBe(pluginId);
		expect(state.dialects.length).toBeGreaterThan(0);
		await expect(dialectSelect.locator('option')).toHaveText(
			state.dialects.map((d: { name: string }) => d.name),
		);
		await expect(dialectSelect).toHaveValue(state.dialect);
		await expect(isolate).toHaveCount(0);

		// Weirpacks are English rules: the section says so and takes none.
		const weirpackNote = options.getByText('Weirpacks are rules for English');
		const browseWeirpacks = options.getByRole('button', { name: 'Browse Weirpacks' });
		await expect(weirpackNote).toBeVisible();
		await expect(browseWeirpacks).toBeDisabled();
		expect((await addWeirpack(options)).error).toContain('rules for English');

		// The dialect is kept for the language, and a dialect the plugin lacks is refused.
		await options.evaluate(
			(dialect) => chrome.runtime.sendMessage({ kind: 'setPluginDialect', dialect }),
			state.dialect,
		);
		const background = await getBackground(context);
		const stored = await background.evaluate(
			async (key) => (await chrome.storage.local.get(key))[key],
			`dialect:${pluginId}`,
		);
		expect(stored).toBe(state.dialect);
		await expect(
			options.evaluate(() =>
				chrome.runtime.sendMessage({ kind: 'setPluginDialect', dialect: 'no-such-dialect' }),
			),
		).rejects.toThrow();
		expect((await languageState(options)).dialect).toBe(state.dialect);

		// English brings back the English dialects and the English-only setting.
		await options.getByRole('combobox', { name: 'Language to check' }).selectOption('en');
		await expect.poll(() => storedLanguage(context), { timeout: 60_000 }).toBe('en');
		await expect(dialectSelect.locator('option')).toHaveCount(5);
		await expect(dialectSelect.locator('option').first()).toHaveText('American English');
		await expect(isolate).toBeVisible();
		expect((await languageState(options)).dialects).toEqual([]);
		await expect(weirpackNote).toHaveCount(0);
		await expect(browseWeirpacks).toBeEnabled();
		// A failure comes back as a message, not as a closed message channel.
		expect((await addWeirpack(options)).error).toContain('failing tests');
	});
});
