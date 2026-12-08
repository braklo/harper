import { existsSync } from 'node:fs';
import path from 'node:path';
import type { BrowserContext, Page } from '@playwright/test';
import { expect, test } from './fixtures';
import {
	getBackground,
	getExtensionId,
	getHarperHighlights,
	getTextarea,
	replaceEditorContent,
} from './testUtils';

// A real language plugin whose checks differ from English, e.g. harper-sk's `harper-sk.wasm`.
const PLUGIN =
	process.env.HARPER_TEST_LANGUAGE_PLUGIN ??
	path.join(import.meta.dirname, 'plugin-fixtures/harper-sk.wasm');
const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';
// Correct Slovak: English flags these words, Slovak does not.
const SLOVAK_TEXT = 'Toto je krátka slovenská veta.';

async function storedLanguage(context: BrowserContext): Promise<string> {
	const background = await getBackground(context);
	return background.evaluate(
		async () => (await chrome.storage.local.get({ language: 'en' })).language,
	);
}

/** Switch the language the way the options page does, and wait until the switch is stored. */
async function chooseLanguage(context: BrowserContext, options: Page, language: string) {
	await options.evaluate(
		(language) =>
			// The first message from a freshly opened options page may lose its reply; the poll checks.
			chrome.runtime
				.sendMessage({ kind: 'setLanguage', language })
				.catch(() => {}),
		language,
	);
	await expect.poll(() => storedLanguage(context), { timeout: 60_000 }).toBe(language);
}

test.describe('language plugin settings reach open pages', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(240_000);

	test('switching the language re-checks unchanged text', async ({ context, page }) => {
		const options = await context.newPage();
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.setInputFiles('#language-plugin-file', PLUGIN);
		const pluginId = await expect
			.poll(() => storedLanguage(context), { timeout: 120_000 })
			.not.toBe('en')
			.then(() => storedLanguage(context));
		await chooseLanguage(context, options, 'en');

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), SLOVAK_TEXT);
		await expect(getHarperHighlights(page).first()).toBeVisible({ timeout: 15000 });

		await chooseLanguage(context, options, pluginId);
		await options.close();

		await expect(getHarperHighlights(page)).toHaveCount(0, { timeout: 15000 });
	});

	test('each language keeps its own ignored suggestions, and a list in the other format does not stop a switch', async ({
		context,
	}) => {
		const options = await context.newPage();
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.setInputFiles('#language-plugin-file', PLUGIN);
		const pluginId = await expect
			.poll(() => storedLanguage(context), { timeout: 120_000 })
			.not.toBe('en')
			.then(() => storedLanguage(context));
		await chooseLanguage(context, options, 'en');

		const background = await getBackground(context);
		const stored = (key: string) =>
			background.evaluate(async (key) => (await chrome.storage.local.get(key))[key], key);

		// What the English linter stores after a suggestion is dismissed.
		const english = '{"context_hashes":[12345]}';
		await background.evaluate(
			(english) => chrome.storage.local.set({ ignoredLints: english }),
			english,
		);
		await chooseLanguage(context, options, pluginId);
		expect(await stored('ignoredLints')).toBe(english);

		// Builds with one list for all languages stored a plugin's hashes under the plain key.
		await chooseLanguage(context, options, 'en');
		await background.evaluate(async (pluginId) => {
			await chrome.storage.local.remove(`ignoredLints:${pluginId}`);
			await chrome.storage.local.set({ ignoredLints: '["abc"]' });
		}, pluginId);
		await chooseLanguage(context, options, pluginId);
		expect(await stored(`ignoredLints:${pluginId}`)).toBe('["abc"]');
		await chooseLanguage(context, options, 'en');
		await options.close();
	});

	test('the options clear ignored suggestions of the current language or of all languages', async ({
		context,
	}) => {
		const options = await context.newPage();
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.setInputFiles('#language-plugin-file', PLUGIN);
		const pluginId = await expect
			.poll(() => storedLanguage(context), { timeout: 120_000 })
			.not.toBe('en')
			.then(() => storedLanguage(context));

		const background = await getBackground(context);
		const stored = () =>
			background.evaluate(async (pluginId) => {
				const all = await chrome.storage.local.get(['ignoredLints', `ignoredLints:${pluginId}`]);
				return [all.ignoredLints, all[`ignoredLints:${pluginId}`]];
			}, pluginId);
		const english = '{"context_hashes":[12345]}';
		const seed = () =>
			background.evaluate(
				({ english, pluginId }) =>
					chrome.storage.local.set({
						ignoredLints: english,
						[`ignoredLints:${pluginId}`]: '["abc"]',
					}),
				{ english, pluginId },
			);
		options.on('dialog', (dialog) => dialog.accept());
		await options.reload();

		await seed();
		await options.getByRole('button', { name: /^Clear for (?!all)/ }).click();
		await expect.poll(stored).toEqual([english, '[]']);

		await seed();
		await options.getByRole('button', { name: 'Clear for all languages' }).click();
		await expect.poll(stored).toEqual([undefined, '[]']);
		await options.close();
	});

	test('a stored dialect this build does not know is dropped', async ({ context, page }) => {
		const background = await getBackground(context);
		// Builds that listed whole languages as dialects stored Slovak as 12.
		await background.evaluate(() => chrome.storage.local.set({ dialect: 12 }));
		// Rebuilds the linter with the stored dialect, as a browser start does.
		const options = await context.newPage();
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.evaluate(() =>
			chrome.runtime.sendMessage({ kind: 'setLanguage', language: 'en' }).catch(() => {}),
		);
		await options.close();

		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), 'This is an test');
		await expect(getHarperHighlights(page)).toHaveCount(1, { timeout: 15000 });
		const dialect = await background.evaluate(
			async () => (await chrome.storage.local.get('dialect')).dialect,
		);
		expect(dialect).not.toBe(12);
	});
});
