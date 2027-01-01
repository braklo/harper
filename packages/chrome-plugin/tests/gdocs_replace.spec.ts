import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { clickHarperHighlight } from './testUtils';

// The `google_docs*` specs need a live document and are skipped by default. This one runs
// everywhere: it mocks only what the bridge uses to apply a suggestion.
const DOC_URL = 'https://docs.google.com/document/d/harper-test/edit';

type PasteBehavior = {
	/** How many pastes to ignore before accepting one. */
	dropped?: number;
	/** How long to wait before changing the text. */
	delayMs?: number;
};

const mockDocHtml = ({ dropped = 0, delayMs = 0 }: PasteBehavior) => `<!doctype html>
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

			let pasteCount = 0;
			const input = document.querySelector('iframe').contentDocument.body;
			input.contentEditable = 'true';
			input.addEventListener('paste', (event) => {
				pasteCount += 1;
				document.body.dataset.pasteCount = pasteCount;
				if (pasteCount <= ${dropped} || !event.clipboardData.types.includes('text/plain')) return;

				const pasted = event.clipboardData.getData('text/plain');
				const apply = () => {
					text = text.slice(0, selection.start) + pasted + text.slice(selection.end);
					const caret = selection.start + pasted.length;
					selection = { start: caret, end: caret };
					render();
				};
				if (${delayMs} > 0) setTimeout(apply, ${delayMs});
				else apply();
			});
		</script>
	</body>
</html>`;

async function getDocText(page: Page): Promise<string> {
	return await page.locator('rect').evaluate((rect) => rect.getAttribute('aria-label') ?? '');
}

async function openMockDoc(page: Page, behavior: PasteBehavior = {}) {
	await page.route(DOC_URL, (route) =>
		route.fulfill({ contentType: 'text/html', body: mockDocHtml(behavior) }),
	);
	await page.goto(DOC_URL);
}

async function applySuggestion(page: Page) {
	expect(await clickHarperHighlight(page, 'an')).toBe(true);
	await page.getByTitle('Click to replace "an" with "a"').click();
}

test('Applies a suggestion in Google Docs', async ({ page }) => {
	await openMockDoc(page);
	await applySuggestion(page);

	await expect.poll(() => getDocText(page)).toBe('This is a test.');
	await expect(page.locator('body')).toHaveAttribute('data-paste-count', '1');
});

test('Pastes again when Google Docs drops the first paste', async ({ page }) => {
	await openMockDoc(page, { dropped: 1 });
	await applySuggestion(page);

	await expect.poll(() => getDocText(page)).toBe('This is a test.');
	await expect(page.locator('body')).toHaveAttribute('data-paste-count', '2');
});

test('Does not paste twice when Google Docs is slow', async ({ page }) => {
	await openMockDoc(page, { delayMs: 100 });
	await applySuggestion(page);

	await expect.poll(() => getDocText(page)).toBe('This is a test.');
	// Longer than the bridge waits for a paste.
	await page.waitForTimeout(500);
	expect(await getDocText(page)).toBe('This is a test.');
	await expect(page.locator('body')).toHaveAttribute('data-paste-count', '1');
});

test('Applies a suggestion that removes text in Google Docs', async ({ page }) => {
	await openMockDoc(page);
	// The extension has injected its bridge once the text is highlighted.
	await expect.poll(() => clickHarperHighlight(page, 'an')).toBe(true);
	await page.evaluate(() => {
		document.dispatchEvent(
			new CustomEvent('harper:gdocs:request', {
				detail: {
					protocol: 'harper-gdocs-bridge/v1',
					requestId: 'remove-text',
					request: {
						kind: 'replaceText',
						start: 7,
						end: 10,
						expectedText: ' an',
						replacementText: '',
						beforeContext: 'This is',
						afterContext: ' test.',
					},
				},
			}),
		);
	});

	await expect.poll(() => getDocText(page)).toBe('This is test.');
});
