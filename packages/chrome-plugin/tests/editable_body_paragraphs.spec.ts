import { expect, test } from './fixtures';
import { getHarperHighlights } from './testUtils';

test('Draws a lint once when the editable root has whitespace between its blocks.', async ({
	page,
}) => {
	await page.goto('http://localhost:8081/editable_body_paragraphs.html');

	const highlights = getHarperHighlights(page);
	await expect(highlights.first()).toBeVisible({ timeout: 24000 });
	// Give a second target time to show up, then expect only the one lint.
	await page.waitForTimeout(2000);
	await expect(highlights).toHaveCount(1);
});
