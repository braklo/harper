import { expect, test } from './fixtures';
import { getHarperHighlights } from './testUtils';

const TEST_PAGE_URL = 'http://localhost:8081/email_quote.html';

test('Skips the quoted message in an e-mail reply.', async ({ page }) => {
	await page.goto(TEST_PAGE_URL);

	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(1, { timeout: 24000 });

	// The one highlight belongs to the user's own text, above the quote.
	const highlightBox = (await highlights.first().boundingBox())!;
	const quoteBox = (await page.locator('blockquote').boundingBox())!;
	expect(highlightBox.y + highlightBox.height).toBeLessThanOrEqual(quoteBox.y);
});

test('Checks a quoted block once the user edits it.', async ({ page }) => {
	await page.goto(TEST_PAGE_URL);

	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(1, { timeout: 24000 });

	await page.locator('blockquote').click();
	await page.keyboard.press('End');
	await page.keyboard.type(' Yes.');

	await expect(highlights).toHaveCount(2, { timeout: 24000 });
});

test('Keeps a list item and the next line apart next to a signature.', async ({ page }) => {
	await page.goto('http://localhost:8081/email_list.html');

	// Only "an test" is flagged, not "documentsIs", and its highlight sits below the list.
	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(1, { timeout: 24000 });

	const highlightBox = (await highlights.first().boundingBox())!;
	const listBox = (await page.locator('ul').boundingBox())!;
	expect(highlightBox.y + highlightBox.height / 2).toBeGreaterThan(listBox.y + listBox.height);
});

test('Checks the text above and below a quote, also while typing.', async ({ page }) => {
	await page.goto('http://localhost:8081/email_quote_inline_reply.html');

	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(2, { timeout: 24000 });

	// The offsets of the text below must not depend on what the quote holds.
	const expectPositions = async () => {
		const boxes = await highlights.evaluateAll((els) =>
			els.map((el) => el.getBoundingClientRect()).map(({ x, y, width }) => ({ x, y, width })),
		);
		boxes.sort((a, b) => a.y - b.y);
		const quote = (await page.locator('blockquote').first().boundingBox())!;
		const word = await page.evaluate(() => {
			const range = document.createRange();
			const text = document.getElementById('below')!.firstChild!;
			const start = text.textContent!.indexOf('an test');
			range.setStart(text, start);
			range.setEnd(text, start + 'an'.length);
			const { x, y } = range.getBoundingClientRect();
			return { x, y };
		});

		expect(boxes).toHaveLength(2);
		expect(boxes[0].y).toBeLessThan(quote.y);
		expect(boxes[1].y).toBeGreaterThan(quote.y + quote.height - 1);
		expect(Math.abs(boxes[1].x - word.x)).toBeLessThan(2);
	};
	await expect(expectPositions).toPass({ timeout: 10000 });

	await page.locator('#below').click();
	await page.keyboard.press('Home');
	await page.keyboard.type('Well. ');

	await expect(expectPositions).toPass({ timeout: 10000 });
	await expect(highlights).toHaveCount(2);
});

for (const variant of ['comment', 'text']) {
	test(`Checks a reply above a quote with a long ${variant}.`, async ({ page }) => {
		await page.goto(`http://localhost:8081/email_quote_large.html?${variant}`);

		const highlights = getHarperHighlights(page);
		await expect(highlights).toHaveCount(1, { timeout: 24000 });
	});
}
