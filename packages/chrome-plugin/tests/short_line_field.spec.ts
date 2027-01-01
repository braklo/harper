import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { getHarperHighlights, replaceEditorContent, waitForHighlightsToSettle } from './testUtils';

// The lines on the test page are 16px high, which is less than the height of the font.
const PAGE = 'http://localhost:8081/short_line_field.html';
const LINE = 'This is an test of the Harper grammar checker.';

async function highlightCount(page: Page, selector: string, text: string): Promise<number> {
	await page.goto(PAGE);
	const field = page.locator(selector);
	await replaceEditorContent(field, text);
	// Filling the field leaves the caret at the end, which can scroll the last line into view.
	await field.press('ControlOrMeta+Home');
	await waitForHighlightsToSettle(page);
	return getHarperHighlights(page).count();
}

test('Highlights the last line of a textarea whose lines are shorter than the font.', async ({
	page,
}) => {
	expect(await highlightCount(page, '#whole', `${LINE}\n${LINE}`)).toBe(2);
});

test('Does not highlight a line that the bottom of the textarea cuts off.', async ({ page }) => {
	expect(await highlightCount(page, '#cut', `${LINE}\n${LINE}`)).toBe(1);
});

test('Highlights a single-line input that is shorter than the font.', async ({ page }) => {
	expect(await highlightCount(page, '#input', LINE)).toBe(1);
});
