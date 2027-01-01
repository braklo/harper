import { expect, test } from './fixtures';
import { getHarperHighlights, replaceEditorContent } from './testUtils';

test('Centers highlights vertically in a tall single-line input.', async ({ page }) => {
	await page.goto('http://localhost:8081/tall_input.html');

	const input = page.locator('#tall');
	await replaceEditorContent(input, 'This is an test of the Harper grammar checker.');

	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(1, { timeout: 24000 });

	const inputBox = (await input.boundingBox())!;
	const highlightBox = (await highlights.first().boundingBox())!;

	// The input centers its text, so the highlight should be centered too, not at the top.
	const inputCenter = inputBox.y + inputBox.height / 2;
	const highlightCenter = highlightBox.y + highlightBox.height / 2;
	expect(Math.abs(highlightCenter - inputCenter)).toBeLessThan(3);
});
