import { expect, test } from './fixtures';
import { getHarperHighlights, getTextarea, replaceEditorContent } from './testUtils';

const TEXT = 'The first line is fine.\nThe second one is fine too.\nThis is an test.';

// Enlarge only the text, like "Zoom text only" in the settings of Firefox does.
test.use({
	launchOptions: {
		firefoxUserPrefs: { 'browser.display.os-zoom-behavior': 2, 'ui.textScaleFactor': 140 },
	},
});

test('Highlights the right word when Firefox enlarges only the text', async ({
	page,
	browserName,
}) => {
	test.skip(browserName !== 'firefox', 'Firefox preference');

	await page.goto('http://localhost:8081/text_zoom.html');
	await replaceEditorContent(getTextarea(page), TEXT);
	const highlights = getHarperHighlights(page);
	await expect(highlights).toHaveCount(1, { timeout: 24000 });

	// The same text in a block of the same size shows where the word is.
	const expected = await page.evaluate((text) => {
		const ruler = document.getElementById('ruler')!;
		ruler.textContent = text;
		const start = text.lastIndexOf('an');
		const range = document.createRange();
		range.setStart(ruler.firstChild!, start);
		range.setEnd(ruler.firstChild!, start + 2);
		const word = range.getBoundingClientRect();
		const box = ruler.getBoundingClientRect();
		return {
			fontSize: Number.parseFloat(getComputedStyle(ruler).fontSize),
			x: word.x - box.x,
			y: word.y - box.y,
			width: word.width,
		};
	}, TEXT);
	expect(expected.fontSize).toBeCloseTo(19.6, 1);

	const field = (await getTextarea(page).boundingBox())!;
	const highlight = (await highlights.first().boundingBox())!;
	expect(Math.abs(highlight.x - field.x - expected.x)).toBeLessThan(1);
	expect(Math.abs(highlight.y - field.y - expected.y)).toBeLessThan(1);
	expect(Math.abs(highlight.width - expected.width)).toBeLessThan(1);
});
