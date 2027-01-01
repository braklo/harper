import { cp, readFile, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { withAnalytics } from './analyticsFixture';
import { test as base, expect } from './fixtures';
import {
	clickHarperHighlight,
	getBackground,
	getTextarea,
	openExtensionPage,
	replaceEditorContent,
} from './testUtils';

const PAGE_URL = 'http://localhost:8081/simple_textarea.html';
const LATEST_VERSION_URL = 'https://writewithharper.com/latestversion';

// Every kind of feedback is on in both builds; only the declaration in the manifest differs.
const undeclared = withAnalytics(1, true, true);
const declared = undeclared.extend({
	pathToExtension: [
		async ({ pathToExtension }, use) => {
			const dir = `${pathToExtension}-declared`;
			await cp(pathToExtension, dir, { recursive: true });
			const file = path.join(dir, 'manifest.json');
			const manifest = JSON.parse(await readFile(file, 'utf8'));
			manifest.browser_specific_settings.gecko.data_collection_permissions = {
				required: ['none'],
			};
			await writeFile(file, JSON.stringify(manifest));
			await use(dir);
			await rm(dir, { recursive: true, force: true });
		},
		{ scope: 'worker' },
	],
});

// Keep tests with the same build on one worker.
base.describe.configure({ mode: 'default' });

for (const { test, name, sends } of [
	{ test: undeclared, name: 'without the declaration', sends: true },
	{ test: declared, name: 'with "no data collected" declared', sends: false },
]) {
	test(`${name}: the suggestion popup ${sends ? 'asks' : 'does not ask'} for feedback`, async ({
		page,
	}) => {
		await page.goto(PAGE_URL);
		await replaceEditorContent(getTextarea(page), 'This is an test.');
		expect(await clickHarperHighlight(page)).toBe(true);
		await expect(page.getByRole('menuitem').first()).toBeVisible();
		await expect(page.locator('.harper-feedback, .harper-report-link')).toHaveCount(sends ? 1 : 0);
	});

	test.describe('background', () => {
		test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background worker.');

		test(`${name}: the background ${sends ? 'sends' : 'refuses'} every kind of feedback`, async ({
			context,
			page,
		}) => {
			await context.route(LATEST_VERSION_URL, (route) => route.fulfill({ status: 204 }));
			const background = await getBackground(context);
			await background.evaluate(async () => {
				await chrome.storage.local.set({ popupState: { page: 'main' } });
				const urls: string[] = [];
				Object.assign(globalThis, { harperSentTo: urls });
				globalThis.fetch = async (input) => {
					urls.push(String(input));
					return new Response(null, { status: 204 });
				};
			});

			await openExtensionPage(context, page, 'popup.html');
			await expect(page.getByText('Settings')).toBeVisible();
			await expect(page.getByRole('button', { name: 'Report a lint' })).toHaveCount(sends ? 1 : 0);
			await expect(page.getByText('Does Harper work well here?')).toHaveCount(sends ? 1 : 0);

			const api = 'https://writewithharper.com/api';
			const responses = await page.evaluate(async (api) => {
				const answers: { success: boolean }[] = [];
				for (const message of [
					{ kind: 'submitSuggestionFeedback', ruleId: 'AnA', rating: 5, comment: '' },
					{ kind: 'submitSuggestionAction', ruleId: 'AnA', action: 'applied' },
					{
						kind: 'postFormData',
						url: `${api}/problematic-lints`,
						formData: { example: 'an test' },
					},
				]) {
					answers.push(await chrome.runtime.sendMessage(message));
				}
				return answers;
			}, api);
			expect(responses.map(({ success }) => success)).toEqual([sends, sends, sends]);
			expect(
				await background.evaluate(
					() => (globalThis as unknown as { harperSentTo: string[] }).harperSentTo,
				),
			).toEqual(
				sends
					? [`${api}/suggestion-feedback`, `${api}/suggestion-action`, `${api}/problematic-lints`]
					: [],
			);
		});
	});
}
