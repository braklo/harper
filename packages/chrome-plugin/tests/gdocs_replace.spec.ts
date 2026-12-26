import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { clickHarperHighlight } from './testUtils';

// The `google_docs*` specs need a live document and are skipped by default. This one runs
// everywhere: it mocks only what the bridge uses to apply a suggestion.
const DOC_URL = 'https://docs.google.com/document/d/harper-test/edit';

const MOCK_DOC_HTML = `<!doctype html>
<html lang="en">
	<head>
		<meta charset="utf-8" />
		<title>Mock Google Docs</title>
	</head>
	<body>
		<div class="kix-appview-editor" style="position: relative; width: 900px; height: 240px">
			<svg width="900" height="240">
				<rect x="48" y="48" width="400" height="18" fill="transparent" data-font-css="16px Arial" />
			</svg>
		</div>
		<iframe class="docs-texteventtarget-iframe"></iframe>
		<script>
			let text = '\\u0003This is an test.\\n';
			let selection = { start: 1, end: 1 };

			const render = () => {
				document.querySelector('rect').setAttribute('aria-label', text.slice(1, -1));
			};
			render();

			window._docs_annotate_getAnnotatedText = async () => ({
				getText: () => text,
				getSelection: () => [selection],
				setSelection: (start, end) => {
					selection = { start, end };
				},
			});

			const input = document.querySelector('iframe').contentDocument.body;
			input.contentEditable = 'true';
			input.addEventListener('paste', (event) => {
				const pasted = event.clipboardData.getData('text/plain');
				if (!pasted) return;
				text = text.slice(0, selection.start) + pasted + text.slice(selection.end);
				selection = { start: selection.start + pasted.length, end: selection.start + pasted.length };
				render();
			});
		</script>
	</body>
</html>`;

async function getDocText(page: Page): Promise<string> {
	return await page.locator('rect').evaluate((rect) => rect.getAttribute('aria-label') ?? '');
}

test('Applies a suggestion in Google Docs', async ({ page }) => {
	await page.route(DOC_URL, (route) =>
		route.fulfill({ contentType: 'text/html', body: MOCK_DOC_HTML }),
	);
	await page.goto(DOC_URL);

	expect(await clickHarperHighlight(page, 'an')).toBe(true);
	await page.getByTitle('Click to replace "an" with "a"').click();

	await expect.poll(() => getDocText(page)).toBe('This is a test.');
});
