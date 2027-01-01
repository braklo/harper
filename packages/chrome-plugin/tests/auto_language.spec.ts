import { existsSync } from 'node:fs';
import type { BrowserContext } from '@playwright/test';
import { expect, test } from './fixtures';
import {
	clickHarperHighlight,
	getBackground,
	getExtensionId,
	getTextarea,
	replaceEditorContent,
} from './testUtils';

// Needs a real language plugin (`harper-sk.wasm`): the echo example knows every word.
const PLUGIN = process.env.HARPER_TEST_LANGUAGE_PLUGIN ?? '';
const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';

async function stored(context: BrowserContext, key: string): Promise<unknown> {
	const background = await getBackground(context);
	return background.evaluate(async (k) => (await chrome.storage.local.get({ [k]: null }))[k], key);
}

test.describe('automatic language', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(240_000);

	test('a rule disabled from a finding belongs to the language of its sentence', async ({
		context,
		page,
	}) => {
		await page.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await page.setInputFiles('#language-plugin-file', PLUGIN);
		await expect.poll(() => stored(context, 'language'), { timeout: 120_000 }).toBe('sk');
		await page.evaluate(() => chrome.storage.local.set({ autoLanguage: true }));

		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(
			getTextarea(page),
			'This is an test of the checker.\n\nDnes je veľmi pekne a slnečno.',
		);
		expect(await clickHarperHighlight(page, 'an')).toBe(true);
		await page.locator('.harper-disable').click();

		await expect
			.poll(async () => JSON.parse(((await stored(context, 'lintConfig')) as string) ?? '{}').AnA)
			.toBe(false);
		// The Slovak rules are stored apart and did not get the English one.
		const slovak = JSON.parse(((await stored(context, 'lintConfig:sk')) as string | null) ?? '{}');
		expect(slovak.AnA).toBeUndefined();
		await expect(page.locator('#harper-highlight[data-problem-text="an"]')).toHaveCount(0);
	});

	test('the label tells when the language of the text is not installed', async ({
		context,
		page,
	}) => {
		await page.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await page.setInputFiles('#language-plugin-file', PLUGIN);
		await expect.poll(() => stored(context, 'language'), { timeout: 120_000 }).toBe('sk');
		await page.evaluate(() => chrome.storage.local.set({ autoLanguage: true }));

		const slovak = 'Včera sme boli s priateľmi na dlhej prechádzke v zasneženom lese za mestom.';
		const german =
			'Gestern haben wir mit unseren Freunden einen langen Spaziergang durch den Wald gemacht.';
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		const badge = page.locator('harper-language-badge');
		await editor.click();
		const shows = (code: string) =>
			expect(badge).toHaveAttribute('data-language', `${code} \u{1F310}`, { timeout: 15000 });

		await editor.fill(german);
		await shows('?');
		await editor.fill(slovak);
		await shows('SK');
		// The cursor is at the end, in the German paragraph.
		await editor.fill(`${slovak}\n\n${german}`);
		await shows('?');
		await editor.press('ControlOrMeta+Home');
		await shows('SK');
	});
});
