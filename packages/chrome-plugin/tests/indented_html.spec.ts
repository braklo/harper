import { expect, test } from './fixtures';

const url = 'http://localhost:8081/harper-indented-html';

// Serialized HTML keeps its indentation, for example an e-mail draft saved and opened again.
// The whitespace is in the DOM but not on screen.
const body = `<!doctype html><html><head><meta charset="utf-8"><title>Indented</title></head><body>
  <div id="editor" contenteditable="true">
        This is an test of the Harper grammar checker.
  </div>
</body></html>`;

test('Highlights the right word in indented HTML.', async ({ context, page }) => {
	await context.route(url, (route) =>
		route.fulfill({ contentType: 'text/html; charset=utf-8', body }),
	);
	await page.goto(url);

	const highlight = page.locator('#harper-highlight[data-problem-text="an"]');
	await expect(highlight).toBeVisible({ timeout: 24000 });

	const word = await page.evaluate(() => {
		const node = document.getElementById('editor')!.firstChild!;
		const start = node.textContent!.indexOf(' an ') + 1;
		const range = document.createRange();
		range.setStart(node, start);
		range.setEnd(node, start + 2);
		const rect = range.getBoundingClientRect();
		return { x: rect.x, width: rect.width };
	});
	const box = (await highlight.boundingBox())!;

	expect(Math.abs(box.x - word.x)).toBeLessThan(2);
	expect(Math.abs(box.width - word.width)).toBeLessThan(2);
});
