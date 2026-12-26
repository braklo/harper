import { expect, test } from './fixtures';
import { getHarperHighlights } from './testUtils';

const origin = 'http://localhost:8081';
const seed = '<p>This is an test of the Harper grammar checker.</p>';

/** A page whose whole document is editable, like an e-mail editor that saves it as the message. */
async function openDesignModePage(
	context: import('@playwright/test').BrowserContext,
	page: import('@playwright/test').Page,
) {
	const url = `${origin}/harper-design-mode`;
	await context.route(url, (route) =>
		route.fulfill({
			contentType: 'text/html; charset=utf-8',
			body: `<!doctype html><html><head><meta charset="utf-8"><title>Design mode</title></head><body>${seed}<script>document.designMode = 'on';</script></body></html>`,
		}),
	);
	await page.goto(url);
}

test('Checks the body of a designMode document without marking it editable.', async ({
	context,
	page,
}) => {
	await openDesignModePage(context, page);

	await expect(getHarperHighlights(page).first()).toBeVisible({ timeout: 24000 });
	expect(await page.evaluate(() => document.body.hasAttribute('contenteditable'))).toBe(false);
});
