import { expect, test } from './fixtures';
import { getBackground, openExtensionPage } from './testUtils';

test.describe('options rule counter', () => {
	test.setTimeout(90_000);
	test.skip(
		({ browserName }) => browserName === 'firefox',
		'Firefox MV3 background context is not exposed reliably in playwright-webextext.',
	);

	test('counts the rules of the linter, not the keys of the saved settings', async ({
		context,
		page,
	}) => {
		const background = await getBackground(context);

		// Settings saved by an older version only know the rules that existed back then.
		await background.evaluate(async () => {
			await chrome.storage.local.set({ lintConfig: JSON.stringify({ RepeatedWords: false }) });
			// Removing a linter setting makes the background build the linter again from storage.
			await chrome.storage.local.remove('dialect');
			// Let the storage listener queue the rebuild before the options page asks for the settings.
			await new Promise((resolve) => setTimeout(resolve, 500));
		});

		await openExtensionPage(context, page, 'options.html');

		const counter = page.getByText(/\d+ total · \d+ customized/);
		await expect(counter).toBeVisible({ timeout: 15000 });
		await expect(counter).toContainText('· 1 customized');

		const total = Number((await counter.textContent())?.match(/(\d+) total/)?.[1]);
		expect(total).toBeGreaterThan(100);
	});
});
