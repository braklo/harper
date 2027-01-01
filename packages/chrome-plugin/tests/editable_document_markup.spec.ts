import { expect, test } from './fixtures';
import { clickHarperHighlight, getHarperHighlights } from './testUtils';

const origin = 'http://localhost:8081';

test('Leaves nothing in an editable document once the popup is closed.', async ({ page }) => {
	// An editable body: an editor saving the document saves everything in it, <head> included.
	await page.goto(`${origin}/editable_body.html`);
	await expect(getHarperHighlights(page).first()).toBeVisible({ timeout: 24000 });

	const popupHosts = page.locator('harper-render-box[popover]');
	const head = () => page.evaluate(() => document.head.innerHTML);
	const headBefore = await head();
	await expect(popupHosts).toHaveCount(0);

	expect(await clickHarperHighlight(page)).toBe(true);
	await expect(popupHosts).toHaveCount(1);
	// Font Awesome must not add its stylesheet to the page for the popup's icon.
	expect(await head()).toBe(headBefore);

	await page.keyboard.press('Escape');
	await expect(page.locator('.harper-container')).toBeHidden();
	await expect(popupHosts).toHaveCount(0);
	expect(await head()).toBe(headBefore);
});
