import { existsSync } from 'node:fs';
import path from 'node:path';
import type { BrowserContext } from '@playwright/test';
import { expect, test } from './fixtures';
import {
	clickHarperHighlight,
	getBackground,
	getExtensionId,
	getHarperHighlights,
	getTextarea,
	replaceEditorContent,
} from './testUtils';

// The `echo` example plugin of harper-plugin-api, language `xx`: it gives its rule `Teh` a name
// (see `just test-chrome-plugin`). Without it this test is skipped.
const PLUGIN =
	process.env.HARPER_TEST_ECHO_PLUGIN ??
	path.join(import.meta.dirname, 'plugin-fixtures/echo.wasm');
const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';

async function storedLanguage(context: BrowserContext): Promise<string> {
	const background = await getBackground(context);
	return background.evaluate(
		async () => (await chrome.storage.local.get({ language: 'en' })).language,
	);
}

test.describe('rule names of a language plugin', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(240_000);

	test('the suggestion box shows the name of a rule instead of its key', async ({
		context,
		page,
	}) => {
		await page.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await page.setInputFiles('#language-plugin-file', PLUGIN);
		await expect.poll(() => storedLanguage(context), { timeout: 120_000 }).toBe('xx');

		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), 'teh cat');
		expect(await clickHarperHighlight(page)).toBe(true);
		const disable = page.locator('.harper-disable');
		await expect(disable).toHaveText('Disable rule “teh” for “the”');

		// The button still turns the rule off by its key.
		await disable.click();
		await expect(getHarperHighlights(page)).toHaveCount(0, { timeout: 15000 });
	});
});
