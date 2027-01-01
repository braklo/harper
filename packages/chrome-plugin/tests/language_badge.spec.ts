import { existsSync } from 'node:fs';
import path from 'node:path';
import type { BrowserContext, Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { getBackground, getExtensionId, getHarperHighlights, getTextarea } from './testUtils';

// A real language plugin, e.g. harper-sk's `harper-sk.wasm`.
const PLUGIN =
	process.env.HARPER_TEST_LANGUAGE_PLUGIN ??
	path.join(import.meta.dirname, 'plugin-fixtures/harper-sk.wasm');
const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';

async function storedLanguage(context: BrowserContext): Promise<string> {
	const background = await getBackground(context);
	return background.evaluate(
		async () => (await chrome.storage.local.get({ language: 'en' })).language,
	);
}

/** Install the plugin from the options page; it becomes the language to check. */
async function installPlugin(context: BrowserContext): Promise<{ options: Page; id: string }> {
	const options = await context.newPage();
	await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
	await options.setInputFiles('#language-plugin-file', PLUGIN);
	await expect.poll(() => storedLanguage(context), { timeout: 120_000 }).not.toBe('en');
	return { options, id: await storedLanguage(context) };
}

/** Switch the language the way the options page and the shortcut do, and wait until it is stored. */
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

test('No language label with English only.', async ({ page }) => {
	await page.goto(TEST_PAGE_URL);
	await getTextarea(page).click();
	await page.waitForTimeout(1000);
	await expect(page.locator('harper-language-badge')).toHaveCount(0);
});

test.describe('language label next to the field', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(240_000);

	test('shows the active language and follows a switch', async ({ context, page }) => {
		const { options, id } = await installPlugin(context);

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		await editor.click();

		const badge = page.locator('harper-language-badge');
		await expect(badge).toHaveAttribute('data-language', id.toUpperCase(), { timeout: 15000 });

		const editorBox = (await editor.boundingBox())!;
		const badgeBox = (await badge.boundingBox())!;
		expect(badgeBox.width).toBeGreaterThan(0);
		expect(badgeBox.y).toBeGreaterThanOrEqual(editorBox.y);
		expect(badgeBox.y + badgeBox.height).toBeLessThanOrEqual(editorBox.y + editorBox.height);
		expect(badgeBox.x + badgeBox.width).toBeLessThanOrEqual(editorBox.x + editorBox.width);
		expect(badgeBox.x + badgeBox.width).toBeGreaterThan(editorBox.x + editorBox.width - 10);

		// The field keeps focus while the language changes, as with the keyboard shortcut.
		await chooseLanguage(context, options, 'en');
		await expect(badge).toHaveAttribute('data-language', 'EN', { timeout: 15000 });
		await chooseLanguage(context, options, id);
		await expect(badge).toHaveAttribute('data-language', id.toUpperCase(), { timeout: 15000 });

		await editor.blur();
		await expect(badge).toHaveCount(0);
	});

	test('is shown only next to fields that are checked', async ({ context, page }) => {
		const { options } = await installPlugin(context);
		await options.close();

		await page.bringToFront();
		await page.goto('http://localhost:8081/language_badge_fields.html');
		const badge = page.locator('harper-language-badge');
		const checked = page.locator('[data-checked="yes"]');
		const skipped = page.locator('[data-checked="no"]');

		// The page says which fields are checked; the highlights have to agree.
		await expect(getHarperHighlights(page)).toHaveCount(await checked.count(), { timeout: 30000 });
		const highlights = await Promise.all(
			(await getHarperHighlights(page).all()).map((highlight) => highlight.boundingBox()),
		);
		for (const field of await checked.all()) {
			const box = (await field.boundingBox())!;
			const inside = highlights.filter((h) => h!.y >= box.y && h!.y < box.y + box.height);
			expect(inside, await field.evaluate((e) => e.outerHTML)).toHaveLength(1);
		}

		for (const field of await skipped.all()) {
			// From a field with the label, so that its absence is not just a late answer.
			await checked.first().click();
			await expect(badge).toHaveCount(1, { timeout: 15000 });
			await field.click();
			await expect(field).toBeFocused();
			await page.waitForTimeout(300);
			await expect(badge, await field.evaluate((e) => e.outerHTML)).toHaveCount(0);
		}

		for (const field of await checked.all()) {
			await skipped.first().click();
			await expect(badge).toHaveCount(0);
			await field.click();
			await expect(badge, await field.evaluate((e) => e.outerHTML)).toHaveCount(1);
		}
	});

	test('keeps its size on a page that styles editable elements', async ({ context, page }) => {
		const { options } = await installPlugin(context);
		await options.close();

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		await editor.click();
		const badge = page.locator('harper-language-badge');
		await expect(badge).toHaveCount(1, { timeout: 15000 });
		const plain = await badge.boundingBox();

		await page.addStyleTag({
			content: '[contenteditable] { width: 100%; padding: 12px; border: 2px solid red; }',
		});
		await editor.blur();
		await expect(badge).toHaveCount(0);
		await editor.click();
		await expect(badge).toHaveCount(1);
		expect(await badge.boundingBox()).toEqual(plain);
	});

	test('writes nothing to the page while nothing changes', async ({ context, page }) => {
		const { options } = await installPlugin(context);
		await options.close();

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		await editor.click();
		await expect(page.locator('harper-language-badge')).toHaveCount(1, { timeout: 15000 });
		await page.waitForTimeout(500);

		// Like a password manager that fills a form again whenever the page changes: each change
		// to the label would make it send more input events, and the two would loop.
		const mutations = await editor.evaluate(async (field) => {
			let count = 0;
			const observer = new MutationObserver((records) => {
				count += records.filter((r) => r.target.nodeName === 'HARPER-LANGUAGE-BADGE').length;
			});
			observer.observe(document, { subtree: true, attributes: true, childList: true });
			for (let i = 0; i < 20; i++) {
				field.dispatchEvent(new Event('input', { bubbles: true }));
				await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 20)));
			}
			observer.disconnect();
			return count;
		});
		expect(mutations).toBe(0);
	});

	test('shows the active language on the toolbar button', async ({ context }) => {
		const background = await getBackground(context);
		const badgeText = () => background.evaluate(() => chrome.action.getBadgeText({}));
		await expect.poll(badgeText, { timeout: 60_000 }).toBe('');

		const { options, id } = await installPlugin(context);
		await expect.poll(badgeText, { timeout: 15000 }).toBe(id.toUpperCase());
		await chooseLanguage(context, options, 'en');
		await expect.poll(badgeText, { timeout: 15000 }).toBe('EN');
		expect(await background.evaluate(() => chrome.action.getTitle({}))).toBe('Harper: English');
	});

	test('marks a detected language with a globe', async ({ context, page }) => {
		const background = await getBackground(context);
		const { id } = await installPlugin(context);
		const button = () =>
			background.evaluate(async () => [
				await chrome.action.getBadgeText({}),
				...(await chrome.action.getBadgeBackgroundColor({})),
			]);
		const setAuto = (auto: boolean) =>
			background.evaluate((auto) => chrome.storage.local.set({ autoLanguage: auto }), auto);
		await expect.poll(button, { timeout: 15000 }).toEqual([id.toUpperCase(), 75, 85, 99, 255]);

		await setAuto(true);
		await expect.poll(button, { timeout: 15000 }).toEqual(['\u{1F310}', 255, 255, 255, 255]);
		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		await editor.click();
		const badge = page.locator('harper-language-badge');
		const detected = `${id.toUpperCase()} \u{1F310}`;
		await expect(badge).toHaveAttribute('data-language', detected, { timeout: 15000 });
		await editor.fill('This is a sentence in English.');
		await expect(badge).toHaveAttribute('data-language', 'EN \u{1F310}', { timeout: 15000 });

		await setAuto(false);
		await expect.poll(button, { timeout: 15000 }).toEqual([id.toUpperCase(), 75, 85, 99, 255]);
		await expect(badge).toHaveAttribute('data-language', id.toUpperCase(), { timeout: 15000 });
	});

	test('follows text that was there before the first answer', async ({ context, page }) => {
		const background = await getBackground(context);
		await installPlugin(context);
		await background.evaluate(async () => {
			await chrome.storage.local.set({ autoLanguage: true });
			// As right after the browser starts: the first answer takes longer than typing a sentence.
			const get = chrome.storage.local.get.bind(chrome.storage.local) as (
				...args: unknown[]
			) => Promise<Record<string, unknown>>;
			chrome.storage.local.get = (async (...args: unknown[]) => {
				if (JSON.stringify(args).includes('domainStatus ')) {
					await new Promise((resolve) => setTimeout(resolve, 2000));
				}
				return get(...args);
			}) as typeof chrome.storage.local.get;
		});

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		const editor = getTextarea(page);
		await editor.click();
		await page.waitForTimeout(500);
		const badge = page.locator('harper-language-badge');
		await expect(badge).toHaveCount(0);
		await editor.fill('This is a sentence in English.');
		await expect(badge).toHaveAttribute('data-language', 'EN \u{1F310}', { timeout: 15000 });
	});

	test('detects the language of a field that had focus from the start', async ({
		context,
		page,
	}) => {
		const background = await getBackground(context);
		await installPlugin(context);
		await background.evaluate(() => chrome.storage.local.set({ autoLanguage: true }));

		await page.route(TEST_PAGE_URL, (route) =>
			route.fulfill({
				contentType: 'text/html',
				body: `<!doctype html><textarea>This is a sentence in English.</textarea>
					<script>document.querySelector('textarea').focus();</script>`,
			}),
		);
		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		await expect(page.locator('harper-language-badge')).toHaveAttribute(
			'data-language',
			'EN \u{1F310}',
			{ timeout: 15000 },
		);
	});

	test('adds no label to a document that is edited as a whole', async ({ context, page }) => {
		const { options } = await installPlugin(context);
		await options.close();

		// Like Thunderbird's compose window: whatever is in the document would be saved with it.
		await page.bringToFront();
		await page.goto('http://localhost:8081/editable_body.html');
		await page.locator('body').click();
		await page.waitForTimeout(1500);
		await expect(page.locator('harper-language-badge')).toHaveCount(0);
		expect(await page.evaluate(() => document.documentElement.outerHTML)).not.toContain(
			'harper-language-badge',
		);
	});

	test('hides the language when the option is off', async ({ context, page }) => {
		const { options } = await installPlugin(context);
		await options.close();

		const background = await getBackground(context);
		await background.evaluate(() => chrome.storage.local.set({ showLanguageBadge: false }));

		await page.bringToFront();
		await page.goto(TEST_PAGE_URL);
		await getTextarea(page).click();
		await page.waitForTimeout(1000);
		await expect(page.locator('harper-language-badge')).toHaveCount(0);

		await background.evaluate(() => chrome.storage.local.set({ showLanguageBadge: true }));
		await expect(page.locator('harper-language-badge')).toHaveCount(1, { timeout: 15000 });
	});
});
