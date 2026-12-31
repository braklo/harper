import type { Page } from '@playwright/test';
import { LANGUAGE_LIST_URL } from '../src/unknownLanguageTexts';
import { expect, test } from './fixtures';
import {
	clickHarperHighlight,
	getHarperHighlights,
	getTextarea,
	replaceEditorContent,
} from './testUtils';

const TEST_PAGE_URL = 'http://localhost:8081/simple_textarea.html';
const GERMAN = 'Heute ist das Wetter wirklich sehr schön und warm.';

/** One mark has a box on every line the sentence wraps onto, each with its whole text. */
async function assertOnlyTheMark(page: Page) {
	const all = getHarperHighlights(page);
	const mark = page.locator(`#harper-highlight[data-problem-text="${GERMAN}"]`);
	await expect.poll(() => mark.count(), { timeout: 12000 }).toBeGreaterThan(0);
	expect(await all.count()).toBe(await mark.count());
}

test.describe('text in a language that is not installed', () => {
	test('is marked once, with an explanation and no rule to disable', async ({ page }) => {
		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), GERMAN);
		await assertOnlyTheMark(page);

		expect(await clickHarperHighlight(page)).toBe(true);
		const popup = page.locator('.harper-popup');
		await expect(popup).toContainText('Language not installed');
		await expect(popup.getByRole('link', { name: 'List of languages' })).toHaveAttribute(
			'href',
			LANGUAGE_LIST_URL,
		);
		await expect(popup).not.toContainText('Disable rule');
		await expect(popup).not.toContainText('Dismiss');
	});

	test('opens by a click only once in a field', async ({ page }) => {
		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), GERMAN);
		await assertOnlyTheMark(page);

		expect(await clickHarperHighlight(page)).toBe(true);
		await page.keyboard.press('Escape');
		await expect(page.locator('.harper-container')).toHaveCount(0);

		const box = (await getHarperHighlights(page).first().boundingBox())!;
		await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
		await page.waitForTimeout(1000);
		await expect(page.locator('.harper-container')).toHaveCount(0);
	});

	test('leaves the errors of the English around it', async ({ page }) => {
		await page.goto(TEST_PAGE_URL);
		await replaceEditorContent(getTextarea(page), `This is an tset.\n\n${GERMAN}`);
		// "an" or "tset" in the English paragraph, and the mark for the German one.
		await expect(page.locator('#harper-highlight[data-problem-text="tset"]')).toHaveCount(1);
		const mark = page.locator(`#harper-highlight[data-problem-text="${GERMAN}"]`);
		await expect.poll(() => mark.count()).toBeGreaterThan(0);
		await expect(page.locator('#harper-highlight[data-problem-text="schön"]')).toHaveCount(0);
	});
});
