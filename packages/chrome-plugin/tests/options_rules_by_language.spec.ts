import { existsSync } from 'node:fs';
import type { BrowserContext, Page } from '@playwright/test';
import { packWeirpackFiles } from 'harper.js';
import { expect, test } from './fixtures';
import { getExtensionId } from './testUtils';

// Needs a real language plugin with Slovak (`harper-sk.wasm`).
const PLUGIN = process.env.HARPER_TEST_LANGUAGE_PLUGIN ?? '';
const TEXT: Record<string, { text: string; problem: string }> = {
	en: {
		text: 'The dog was happy and it is verry nice to go for a walk with him.',
		problem: 'verry',
	},
	sk: {
		text: 'Včera sme boli na prechádzke v zasneženom lese a potom sme išli velky kus domov pešo.',
		problem: 'velky',
	},
};

test.describe('the rules of each language with automatic detection', () => {
	test.skip(({ browserName }) => browserName === 'firefox', 'Uses the background service worker.');
	test.skip(!existsSync(PLUGIN), `no language plugin at ${PLUGIN}`);
	test.setTimeout(120_000);

	const send = (page: Page, message: object) =>
		page.evaluate((message) => chrome.runtime.sendMessage(message), message);
	const stored = (page: Page, key: string) =>
		page.evaluate(async (key) => (await chrome.storage.local.get({ [key]: null }))[key], key);
	/** The rules of a language that are not left at their default. */
	const changed = async (page: Page, key: string): Promise<Record<string, boolean>> =>
		Object.fromEntries(
			Object.entries(JSON.parse(((await stored(page, key)) as string | null) ?? '{}')).filter(
				([, value]) => value !== null,
			),
		) as Record<string, boolean>;
	const tab = (page: Page, name: string) => page.getByRole('tab', { name, exact: true });
	const counter = (page: Page) => page.getByText(/\d+ total · \d+ customized/);
	const total = async (page: Page) =>
		Number((await counter(page).textContent())?.match(/\d+/)?.[0]);

	/** The options page with Slovak added, Slovak for short text and each sentence in its language. */
	async function openOptions(context: BrowserContext): Promise<Page> {
		const options = await context.newPage();
		options.on('dialog', (dialog) => dialog.accept());
		await options.goto(`chrome-extension://${await getExtensionId(context)}/options.html`);
		await options.setInputFiles('#language-plugin-file', PLUGIN);
		await expect.poll(() => stored(options, 'language'), { timeout: 60_000 }).toBe('sk');
		await expect(options.getByRole('tab')).toHaveCount(0);
		await options.locator('#auto-language').check();
		await expect(tab(options, 'Slovenčina')).toHaveAttribute('aria-selected', 'true');
		await expect(counter(options)).toBeVisible({ timeout: 15000 });
		return options;
	}

	test('a tab shows the rules of its language and does not change the language for short text', async ({
		context,
	}) => {
		const options = await openOptions(context);
		const short = options.getByRole('combobox', { name: 'Language for short text' });
		const slovakRules = await total(options);

		await tab(options, 'English').click();
		await expect(counter(options)).toBeVisible({ timeout: 15000 });
		expect(await total(options)).toBeGreaterThan(slovakRules * 5);
		await expect(options.getByRole('tabpanel', { name: 'Rules for English' })).toBeVisible();
		await expect(short).toHaveValue('sk');
		expect(await stored(options, 'language')).toBe('sk');

		await options
			.getByRole('combobox', { name: 'Dialect', exact: true })
			.selectOption('British English');
		await expect.poll(() => stored(options, 'dialect')).toBe(1);

		await short.selectOption('en');
		await expect.poll(() => stored(options, 'language')).toBe('en');
		await short.selectOption('sk');
		await expect.poll(() => stored(options, 'language')).toBe('sk');
		await expect(tab(options, 'English')).toHaveAttribute('aria-selected', 'true');

		await options.locator('#auto-language').uncheck();
		await expect(options.getByRole('tab')).toHaveCount(0);
		await expect.poll(() => total(options)).toBe(slovakRules);
	});

	test('a change is saved for the language of its tab, also when the tabs change quickly', async ({
		context,
	}) => {
		const options = await openOptions(context);
		const group = (name: RegExp) => options.getByRole('combobox', { name });

		await group(/^Pravopis: set all/).selectOption('disable');
		await tab(options, 'English').click();
		await group(/^Initialisms: set all/).selectOption('disable');
		await tab(options, 'Slovenčina').click();
		await group(/^Predložky: set all/).selectOption('disable');
		await tab(options, 'English').click();
		await expect(group(/^Initialisms: set all/)).toHaveValue('disable');

		await expect
			.poll(async () => Object.keys(await changed(options, 'lintConfig:sk')).length)
			.toBe(3);
		const english = await changed(options, 'lintConfig');
		expect(Object.keys(english).length).toBeGreaterThan(10);
		const slovak = await changed(options, 'lintConfig:sk');
		expect(slovak.SlovakSpellCheck).toBe(false);
		expect(Object.keys(slovak).filter((rule) => rule in english)).toEqual([]);

		await options.reload();
		await expect(group(/^Pravopis: set all/)).toHaveValue('disable', { timeout: 15000 });
		await options.getByRole('button', { name: 'Reset to Defaults' }).click();
		await expect.poll(() => changed(options, 'lintConfig:sk')).toEqual({});
		expect(await changed(options, 'lintConfig')).toEqual(english);
	});

	test('a rule turned off next to a text stays off after a change on the open page', async ({
		context,
	}) => {
		const options = await openOptions(context);
		// The popup next to a text sends the same.
		const other = await context.newPage();
		await other.goto(options.url());
		await send(other, { kind: 'setRuleEnabled', ruleId: 'SlovakSpellCheck', enabled: false });

		await expect(options.getByRole('combobox', { name: /^Pravopis: set all/ })).toHaveValue(
			'disable',
		);
		await options.getByRole('combobox', { name: /^Predložky: set all/ }).selectOption('disable');
		await expect
			.poll(async () => Object.keys(await changed(options, 'lintConfig:sk')).length)
			.toBe(3);
		expect((await changed(options, 'lintConfig:sk')).SlovakSpellCheck).toBe(false);
	});

	for (const [set, other] of [
		['en', 'sk'],
		['sk', 'en'],
	]) {
		test(`clearing ignored suggestions brings them back in ${other} with ${set} for short text`, async ({
			context,
		}) => {
			const options = await openOptions(context);
			await send(options, { kind: 'setLanguage', language: set });
			await send(options, {
				kind: 'setDomainStatus',
				domain: 'example.com',
				enabled: true,
				overrideValue: true,
			});
			const findings = async () => {
				const { lints } = await send(options, {
					kind: 'lint',
					domain: 'example.com',
					text: TEXT[other].text,
					options: {},
				});
				return (
					Object.values(lints).flat() as { problem_text: string; context_hash: string }[]
				).filter(({ problem_text }) => problem_text === TEXT[other].problem);
			};
			const name = other === 'sk' ? 'Slovenčina' : 'English';
			for (const button of ['Clear for all languages', `Clear for ${name}`]) {
				const [finding] = await findings();
				expect(finding).toBeDefined();
				await send(options, { kind: 'ignoreLint', contextHash: String(finding.context_hash) });
				expect(await findings()).toHaveLength(0);

				await options.getByRole('button', { name: button, exact: true }).click();
				await expect(options.getByText('Ignored suggestions cleared.')).toBeVisible();
				await expect.poll(async () => (await findings()).length).toBe(1);
				await options.reload();
				await expect(counter(options)).toBeVisible({ timeout: 15000 });
			}
		});
	}

	test('a Weirpack can be added with Slovak for short text and checks English', async ({
		context,
	}) => {
		const options = await openOptions(context);
		const pack = packWeirpackFiles(
			new Map([
				[
					'manifest.json',
					JSON.stringify({
						name: 'Test pack',
						author: 'Anonymous',
						version: '1.0.0',
						description: '',
						license: 'MIT',
					}),
				],
				['annotations.json', '{"affixes": {}, "properties": {}}'],
				['dictionary.dict', '1000\n\n'],
				[
					'TestRule.weir',
					'expr main snowy\nlet message "No snow here."\nlet description "Test."\nlet kind "Miscellaneous"\nlet becomes "sunny"\n\ntest "A snowy day." "A sunny day."\n',
				],
			]),
		);
		await expect(options.getByRole('button', { name: 'Browse Weirpacks' })).toBeEnabled();
		await options.setInputFiles('input[accept^=".weirpack"]', {
			name: 'test.weirpack',
			mimeType: 'application/zip',
			buffer: Buffer.from(pack),
		});
		await expect(options.getByText('Test pack v1.0.0')).toBeVisible({ timeout: 15000 });

		await send(options, {
			kind: 'setDomainStatus',
			domain: 'example.com',
			enabled: true,
			overrideValue: true,
		});
		const { lints } = await send(options, {
			kind: 'lint',
			domain: 'example.com',
			text: 'Yesterday we took a long walk through the snowy forest near here.',
			options: {},
		});
		expect(JSON.stringify(lints)).toContain('No snow here.');
	});
});
