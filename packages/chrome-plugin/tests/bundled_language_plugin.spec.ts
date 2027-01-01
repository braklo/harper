import path from 'node:path';
import type { BrowserContext, Page } from '@playwright/test';
import { expect, test } from './fixtures';
import {
	assertPageHasNHighlights,
	clickHarperHighlight,
	getBackground,
	getExtensionId,
	getHarperHighlights,
	getTextarea,
	replaceEditorContent,
} from './testUtils';

// These tests need a build that bundles a plugin and starts with its language, e.g.
// `HARPER_BUNDLED_PLUGINS=…/harper-sk.wasm HARPER_DEFAULT_LANGUAGE=sk pnpm zip-for-chrome`, run
// with `HARPER_TEST_BUNDLED_LANGUAGE=sk`. They expect Slovak: one typo in a Slovak sentence.
const LANGUAGE = process.env.HARPER_TEST_BUNDLED_LANGUAGE;
const SENTENCE_WITH_ONE_TYPO = 'Dnes je pekný denn.';
const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';

async function stored(context: BrowserContext, key: string): Promise<unknown> {
	const background = await getBackground(context);
	return background.evaluate(async (k) => (await chrome.storage.local.get(k))[k], key);
}

async function openOptions(context: BrowserContext, page: Page) {
	await page.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
}

function languageRow(page: Page, text: string) {
	return page.locator('div.flex.items-center.justify-between.text-sm').filter({ hasText: text });
}

/**
 * Stop the background service worker, as the browser does when it is idle, and wake it up again
 * from the options page: the background starts over and reads the stored language anew.
 */
async function restartBackground(context: BrowserContext, page: Page): Promise<void> {
	await openOptions(context, page);
	const cdp = await context.newCDPSession(page);
	await cdp.send('ServiceWorker.enable');
	await cdp.send('ServiceWorker.stopAllWorkers');
	await cdp.detach();
	await openOptions(context, page);
}

/** The stored language, read from an extension page (the old worker handle is gone). */
async function storedLanguageFromPage(page: Page): Promise<unknown> {
	return page.evaluate(async () => (await chrome.storage.local.get('language')).language);
}

async function expectOneSlovakTypo(page: Page) {
	await page.goto(TEST_PAGE_URL);
	await replaceEditorContent(getTextarea(page), SENTENCE_WITH_ONE_TYPO);
	await assertPageHasNHighlights(page, 1);
}

test('a new installation checks the bundled language', async ({ page }) => {
	test.skip(LANGUAGE == null, 'needs a build with a bundled plugin (HARPER_TEST_BUNDLED_LANGUAGE)');
	// No background access here, so this runs in Firefox as well.
	await expectOneSlovakTypo(page);
});

test('text in a language that is not installed is explained in the bundled language', async ({
	page,
}) => {
	test.skip(LANGUAGE !== 'sk', 'only the Slovak texts are part of the extension');
	await page.goto(TEST_PAGE_URL);
	await replaceEditorContent(
		getTextarea(page),
		'Heute ist das Wetter wirklich sehr schön und warm.',
	);
	await expect(getHarperHighlights(page).first()).toBeVisible({ timeout: 60_000 });
	expect(await clickHarperHighlight(page)).toBe(true);
	await expect(page.locator('.harper-popup')).toContainText('Jazyk nie je nainštalovaný');
});

test.describe('bundled language plugin', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(LANGUAGE == null, 'needs a build with a bundled plugin (HARPER_TEST_BUNDLED_LANGUAGE)');
	test.setTimeout(240_000);

	test('a new profile checks the bundled language, which cannot be removed', async ({
		context,
		page,
	}) => {
		await expect.poll(() => stored(context, 'language'), { timeout: 60_000 }).toBe(LANGUAGE);
		await expectOneSlovakTypo(page);

		await openOptions(context, page);
		const row = languageRow(page, `(${LANGUAGE},`);
		await expect(row).toContainText('included in the extension');
		await expect(row.getByRole('button', { name: 'Remove' })).toHaveCount(0);
	});

	test('a plugin the user adds replaces the bundled one until it is removed', async ({
		context,
		page,
		pathToExtension,
	}) => {
		// The same file the build bundled, now added by the user.
		await openOptions(context, page);
		await page.setInputFiles(
			'#language-plugin-file',
			path.join(pathToExtension, `plugins/harper-${LANGUAGE}.wasm`),
		);
		const row = languageRow(page, `(${LANGUAGE},`);
		await expect(row).toContainText('replaces the one included in the extension', {
			timeout: 120_000,
		});
		await expect(row).toHaveCount(1);

		await row.getByRole('button', { name: 'Remove' }).click();
		await expect(row).toContainText('included in the extension', { timeout: 120_000 });
		await expect(row).not.toContainText('replaces');
		expect(await stored(context, 'language')).toBe(LANGUAGE);
		await expectOneSlovakTypo(page);
	});

	test('the new profile keeps the bundled language after the background restarts', async ({
		context,
		page,
	}) => {
		await expect.poll(() => stored(context, 'language'), { timeout: 60_000 }).toBe(LANGUAGE);
		await restartBackground(context, page);
		expect(await storedLanguageFromPage(page)).toBe(LANGUAGE);
		await expectOneSlovakTypo(page);
	});

	test('a stored language without its plugin is reported', async ({ context, page }) => {
		const background = await getBackground(context);
		await background.evaluate(() => chrome.storage.local.set({ language: 'xx' }));
		await restartBackground(context, page);
		await expect(page.locator('#language-missing')).toContainText('“xx” is not installed', {
			timeout: 60_000,
		});
		expect(await storedLanguageFromPage(page)).toBe('xx');
		expect(await page.evaluate(() => chrome.action.getBadgeText({}))).toBe('!');

		await page.evaluate(() => chrome.storage.local.set({ popupState: { page: 'main' } }));
		await page.goto(`chrome-extension://${await getExtensionId(context)}/popup.html`);
		await expect(page.getByRole('alert')).toContainText('“xx” is not installed');
	});

	test('a stored language wins over the default', async ({ context, page }) => {
		await expect.poll(() => stored(context, 'language'), { timeout: 60_000 }).toBe(LANGUAGE);
		const background = await getBackground(context);
		await background.evaluate(() => chrome.storage.local.set({ language: 'en' }));

		// Until the background starts over, it still checks Slovak.
		await restartBackground(context, page);
		expect(await storedLanguageFromPage(page)).toBe('en');

		// English: every word of the Slovak sentence is a typo.
		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), SENTENCE_WITH_ONE_TYPO);
		await expect
			.poll(() => page.locator('#harper-highlight').count(), { timeout: 60_000 })
			.toBeGreaterThan(1);
	});

	test('a profile that used Harper before keeps English', async ({ context, page }) => {
		const background = await getBackground(context);
		await background.evaluate(() => chrome.storage.local.remove('language'));
		expect(await stored(context, 'installedOn')).toEqual(expect.any(String));

		// The background stores the language it started with, so this shows it started over.
		await restartBackground(context, page);
		await expect.poll(() => storedLanguageFromPage(page), { timeout: 60_000 }).toBe('en');

		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), 'This is an test');
		await assertPageHasNHighlights(page, 1);
	});
});
