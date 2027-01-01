import {
	createBinaryModuleFromUrl,
	Dialect,
	type LintConfig,
	type Linter,
	type LintOptions,
	LocalLinter,
	type OtherLanguageText,
	PluginLinter,
	unpackWeirpackBytes,
} from 'harper.js';
import {
	SuggestionAction,
	UNKNOWN_LANGUAGE_KIND,
	type UnpackedLint,
	type UnpackedLintGroups,
	unpackLint,
} from 'lint-framework';
import { readBundleIndex } from '../bundledPlugins';
import type { PopupState } from '../PopupState';
import { getPluginSource, listPlugins } from '../pluginStore';
import {
	ActivationKey,
	type AddToUserDictionaryRequest,
	type AddWeirpackRequest,
	type ClearIgnoredLintsRequest,
	type ClearIgnoredLintsResponse,
	createUnitResponse,
	type DetectLanguageRequest,
	type DetectLanguageResponse,
	type GetActivationKeyResponse,
	type GetConfigRequest,
	type GetConfigResponse,
	type GetConfiguredDomainsResponse,
	type GetDefaultStatusResponse,
	type GetDelayRequest,
	type GetDelayResponse,
	type GetDialectRequest,
	type GetDialectResponse,
	type GetDomainStatusRequest,
	type GetDomainStatusResponse,
	type GetEnabledDomainsResponse,
	type GetHotkeyResponse,
	type GetInstalledOnRequest,
	type GetInstalledOnResponse,
	type GetIsolateEnglishResponse,
	type GetLanguageRequest,
	type GetLanguageResponse,
	type GetLintDescriptionsRequest,
	type GetLintDescriptionsResponse,
	type GetReviewedRequest,
	type GetReviewedResponse,
	type GetStructuredConfigRequest,
	type GetStructuredConfigResponse,
	type GetUserDictionaryResponse,
	type GetWeirpacksResponse,
	type Hotkey,
	type IgnoreLintRequest,
	type LintRequest,
	type LintResponse,
	type OpenReportErrorRequest,
	type PostFormDataRequest,
	type PostFormDataResponse,
	type RemoveWeirpackRequest,
	type Request,
	type ResetDomainRequest,
	type Response,
	type SetActivationKeyRequest,
	type SetConfigRequest,
	type SetDefaultDomainsStatusRequest,
	type SetDefaultStatusRequest,
	type SetDelayRequest,
	type SetDialectRequest,
	type SetDomainStatusRequest,
	type SetDomainStatusResponse,
	type SetHotkeyRequest,
	type SetIsolateEnglishRequest,
	type SetLanguageRequest,
	type SetPluginDialectRequest,
	type SetReviewedRequest,
	type SetRuleEnabledRequest,
	type SetUserDictionaryRequest,
	type SubmitSuggestionActionRequest,
	type SubmitSuggestionActionResponse,
	type SubmitSuggestionFeedbackRequest,
	type SubmitSuggestionFeedbackResponse,
	type UnitResponse,
	type WeirpackMeta,
} from '../protocol';
import transmitsNoData from '../transmitsNoData';
import { LANGUAGE_LIST_URL, unknownLanguageTexts } from '../unknownLanguageTexts';
import {
	type Checked,
	type LinterSource,
	languageAtCursor,
	lintAuto,
	lintFixed,
	type UnknownStretch,
} from './autoLanguage';
import { detectBrowserDialect } from './detectDialect';

console.log('background is running');

chrome.runtime.onInstalled.addListener((details) => {
	if (details.reason === chrome.runtime.OnInstalledReason.INSTALL) {
		chrome.runtime.setUninstallURL('https://writewithharper.com/uninstall-browser-extension');
		chrome.tabs.create({
			url: 'https://writewithharper.com/install-browser-extension',
		});
	}
});

chrome.runtime.onMessage.addListener((request, sender, sendResponse) => {
	handleRequest(request, sender).then(sendResponse);

	return true;
});

/** Read the current popup state and the tab that triggered it from storage. */
async function getReportTabState() {
	const result = await chrome.storage.local.get(['popupState', 'reportTabId']);
	return {
		popupPage: result.popupState?.page as string | undefined,
		reportTabId: result.reportTabId as number | undefined,
	};
}

/** Reset the popup back to the main page, clearing any in-progress report. */
async function clearReportState(): Promise<void> {
	await chrome.storage.local.set({ popupState: { page: 'main' } });
}

chrome.tabs.onActivated.addListener(async ({ tabId }) => {
	const { popupPage, reportTabId } = await getReportTabState();
	if (popupPage === 'report-error' && reportTabId !== tabId) {
		await clearReportState();
	}
});

chrome.tabs.onUpdated.addListener(async (tabId, changeInfo) => {
	if (!changeInfo.url) return;
	const { popupPage, reportTabId } = await getReportTabState();
	if (popupPage === 'report-error' && reportTabId === tabId) {
		await clearReportState();
	}
});

let linter: Linter;
/** `en`, or the id of the language plugin the linter was built from. */
let language = 'en';
/** The names the language plugin gives its rules, by their key. Empty for English. */
let ruleLabels: Record<string, string> = {};
const WEIRPACKS_KEY = 'weirpacks';
const linterStorageKeys = [
	'dialect',
	'ignoredLints',
	'lintConfig',
	WEIRPACKS_KEY,
	'userDictionary',
];
let linterHasPersistedState = false;
const defaultEnabledDomains = [
	'old.reddit.com',
	'sh.reddit.com',
	'www.reddit.com',
	'chatgpt.com',
	'www.perplexity.ai',
	'textarea.online',
	'onlinenotepad.org',
	'webmail.porkbun.com',
	'mail.google.com',
	'trix-editor.org',
	'github.com',
	'linear.app',
	'messages.google.com',
	'blank.page',
	'blankpage.im',
	'froala.com',
	'playground.lexical.dev',
	'discord.com',
	'www.youtube.com',
	'www.instagram.com',
	'web.whatsapp.com',
	'outlook.live.com',
	'www.linkedin.com',
	'bsky.app',
	'pootlewriter.com',
	'www.tumblr.com',
	'dayone.me',
	'medium.com',
	'x.com',
	'www.notion.so',
	'hashnode.com',
	'www.slatejs.org',
	'localhost',
	'writewithharper.com',
	'prosemirror.net',
	'draftjs.org',
	'gitlab.com',
	'core.trac.wordpress.org',
	'write.ellipsus.com',
	'www.facebook.com',
	'www.upwork.com',
	'news.ycombinator.com',
	'classroom.google.com',
	'quilljs.com',
	'www.wattpad.com',
	'ckeditor.com',
	'app.slack.com',
	'openrouter.ai',
	'claude.ai',
	'docs.google.com',
	'gemini.google.com',
	'typst.app',
	'steamcommunity.com',
	'store.steampowered.com',
	'steampowered.com',
	'help.steampowered.com',
	'assistant.kagi.com',
	'spicychat.ai',
	'studio.novlr.org',
	'app.dabblewriter.com',
] as const;
const defaultEnabledDomainSet = new Set<string>(defaultEnabledDomains);

let linterReady = getStartLanguage()
	.finally(() => setInstalledOnIfMissing())
	.then(async ({ language: l, stored }) => {
		language = l;
		await setDialect(await getDialect());
		// Keep the language a new profile starts with, so it stays once the profile is not new.
		if (!stored && (await readBundleIndex()).defaultLanguage !== 'en') {
			await chrome.storage.local.set({ language });
		}
	})
	.catch((err) => console.error('Failed to initialize linter:', err));

chrome.storage.onChanged.addListener((changes, areaName) => {
	if (areaName !== 'local') {
		return;
	}

	const resetLinter = linterStorageKeys.some((key) => {
		const change = changes[key];
		return change != null && change.oldValue !== undefined && change.newValue === undefined;
	});

	if (resetLinter) {
		linterReady = linterReady
			.then(async () => {
				await initializeLinter(await getDialect());
				linterHasPersistedState = false;
			})
			.catch((err) => console.error('Failed to reset linter:', err));
	}
});

// With a language plugin installed, a keyboard shortcut (set in the browser's extension shortcuts)
// goes round English and the installed languages.
chrome.commands?.onCommand.addListener((command) => {
	if (command !== 'switch-language') return;
	linterReady = linterReady
		.then(async () => {
			const installed = (await listPlugins()).map((p) => p.id);
			const choices = ['en', ...installed, ...(installed.length > 0 ? ['auto'] : [])];
			const current = (await getAutoLanguage()) ? 'auto' : language;
			const next = choices[(choices.indexOf(current) + 1) % choices.length];
			if (next === 'auto') {
				// The set language stays: auto assumes it for a text too short to tell.
				await chrome.storage.local.set({ autoLanguage: true });
			} else {
				await chrome.storage.local.set({ autoLanguage: false });
				if (next !== language) await setLanguage(next);
			}
			await showLanguageOnIcon().catch((err) => console.error('Failed to show the language:', err));
		})
		.catch((err) => console.error('Failed to switch language:', err));
});

/** Await this function to "wait" for the linter to boot up. */
async function ensureLinterReady() {
	await linterReady;
}

async function enableDefaultDomains() {
	for (const item of defaultEnabledDomains) {
		if (!(await isDomainSet(item))) {
			await setDomainEnable(item, true);
		}
	}
}

const defaultDomainsReady = enableDefaultDomains().catch((err) =>
	console.error('Failed to enable default domains:', err),
);

function handleRequest(message: Request, sender?: chrome.runtime.MessageSender): Promise<Response> {
	console.log(`Handling ${message.kind} request`);

	switch (message.kind) {
		case 'lint':
			return handleLint(message, sender);
		case 'getConfig':
			return handleGetConfig(message);
		case 'getStructuredConfig':
			return handleGetStructuredConfig(message);
		case 'setConfig':
			return handleSetConfig(message);
		case 'setRuleEnabled':
			return handleSetRuleEnabled(message);
		case 'getLintDescriptions':
			return handleGetLintDescriptions(message);
		case 'setDialect':
			return handleSetDialect(message);
		case 'getDialect':
			return handleGetDialect(message);
		case 'getLanguage':
			return handleGetLanguage(message);
		case 'detectLanguage':
			return handleDetectLanguage(message);
		case 'setLanguage':
			return handleSetLanguage(message);
		case 'setPluginDialect':
			return handleSetPluginDialect(message);
		case 'getIsolateEnglish':
			return handleGetIsolateEnglish();
		case 'setIsolateEnglish':
			return handleSetIsolateEnglish(message);
		case 'getOpenSuggestionsOnHover':
			return chrome.storage.local.get({ openSuggestionsOnHover: false }).then((stored) => ({
				kind: 'getOpenSuggestionsOnHover',
				enabled: stored.openSuggestionsOnHover === true,
			}));
		case 'setOpenSuggestionsOnHover':
			return chrome.storage.local
				.set({ openSuggestionsOnHover: message.enabled === true })
				.then(createUnitResponse);
		case 'getDelay':
			return handleGetDelay(message);
		case 'setDelay':
			return handleSetDelay(message);
		case 'getDomainStatus':
			return handleGetDomainStatus(message);
		case 'setDomainStatus':
			return handleSetDomainStatus(message);
		case 'getConfiguredDomains':
			return handleGetConfiguredDomains();
		case 'setDefaultDomainsStatus':
			return handleSetDefaultDomainsStatus(message);
		case 'resetDomain':
			return handleResetDomain(message);
		case 'addToUserDictionary':
			return handleAddToUserDictionary(message);
		case 'clearIgnoredLints':
			return handleClearIgnoredLints(message);
		case 'ignoreLint':
			return handleIgnoreLint(message);
		case 'setDefaultStatus':
			return handleSetDefaultStatus(message);
		case 'getDefaultStatus':
			return handleGetDefaultStatus();
		case 'getEnabledDomains':
			return handleGetEnabledDomains();
		case 'getUserDictionary':
			return handleGetUserDictionary();
		case 'setUserDictionary':
			return handleSetUserDictionary(message);
		case 'getActivationKey':
			return handleGetActivationKey();
		case 'setActivationKey':
			return handleSetActivationKey(message);
		case 'getHotkey':
			return handleGetHotkey();
		case 'setHotkey':
			return handleSetHotkey(message);
		case 'openReportError':
			return handleOpenReportError(message, sender);
		case 'openOptions':
			chrome.runtime.openOptionsPage();
			return Promise.resolve(createUnitResponse());
		case 'postFormData':
			return handlePostFormData(message);
		case 'submitSuggestionAction':
			return handleSubmitSuggestionAction(message);
		case 'submitSuggestionFeedback':
			return handleSubmitSuggestionFeedback(message);
		case 'getInstalledOn':
			return handleGetInstalledOn(message);
		case 'getReviewed':
			return handleGetReviewed(message);
		case 'setReviewed':
			return handleSetReviewed(message);
		case 'getWeirpacks':
			return handleGetWeirpacks();
		case 'addWeirpack':
			return handleAddWeirpack(message);
		case 'removeWeirpack':
			return handleRemoveWeirpack(message);
	}
}

/** Handle a request for linting. */
async function handleLint(
	req: LintRequest,
	sender?: chrome.runtime.MessageSender,
): Promise<LintResponse> {
	await ensureLinterReady();
	await resetLinterIfPersistedStateWasCleared();

	// Keep the content-script keepalive ping cheap; empty requests should not hit inheritance or linting.
	if (req.text.length === 0) {
		return { kind: 'lints', lints: {} };
	}

	if (!(await shouldLintForRequest(req, sender))) {
		return { kind: 'lints', lints: {} };
	}

	const isolateEnglish = req.options?.isolateEnglish === true || (await getIsolateEnglish());
	const options = { ...req.options, isolateEnglish };
	const unpackedBySource: UnpackedLintGroups = {};
	const checked = await lintByLanguage(req.text, options);
	for (const part of checked.parts) {
		const labels = part.language === language ? ruleLabels : await getSideRuleLabels(part.language);
		for (const [source, lints] of Object.entries(part.lints)) {
			const unpacked = await Promise.all(
				lints.map((lint) => unpackLint(req.text, lint, part.linter)),
			);
			for (const lint of unpacked) {
				lint.rule_label = labels[source];
				if (part.language !== language) {
					lintLanguages.set(lint.context_hash, part.language);
				}
			}

			// Free the lints
			lints.forEach((l) => {
				l.free();
			});

			// Two languages may have a rule of the same name.
			unpackedBySource[source] = [...(unpackedBySource[source] ?? []), ...unpacked];
		}
	}
	if (checked.unknown.length > 0) {
		const texts = await unknownLanguageTexts();
		unpackedBySource[UNKNOWN_LANGUAGE_KIND] = checked.unknown.map((stretch) =>
			unknownLanguageLint(req.text, stretch, texts),
		);
	}

	// Every lint carries the checked text as its `source`. Sent with each one, a long text with
	// many lints made a reply of thousands of copies (about 1 GB for 58,000 characters with
	// 9,880 lints), so the text goes back once and `ProtocolClient.lint` puts it into the lints.
	for (const lints of Object.values(unpackedBySource)) {
		for (const lint of lints) {
			lint.source = '';
		}
	}

	return { kind: 'lints', lints: unpackedBySource };
}

/** Says once, for a whole stretch of text, that no installed language can check it. */
function unknownLanguageLint(
	text: string,
	{ start, end }: UnknownStretch,
	texts: Awaited<ReturnType<typeof unknownLanguageTexts>>,
): UnpackedLint {
	return {
		span: { start, end },
		message_html: `<p>${texts['unknownLanguage.body']}</p>`,
		problem_text: text.slice(start, end),
		lint_kind: UNKNOWN_LANGUAGE_KIND as UnpackedLint['lint_kind'],
		lint_kind_pretty: texts['unknownLanguage.title'],
		suggestions: [],
		context_hash: `unknown-language:${start}:${end}`,
		source: text,
		unknown_language: {
			list: texts['unknownLanguage.list'],
			list_url: LANGUAGE_LIST_URL,
			settings: texts['unknownLanguage.settings'],
		},
	};
}

/** The lints of `text`, by the linter they come from: one, unless the language is not simply the
 * set one. */
async function lintByLanguage(text: string, options: LintOptions): Promise<Checked> {
	// Without a plugin there is only English to check in, but text in another language is still
	// worth telling apart.
	const installed = (await listPlugins()).length > 0;
	if (installed && (await getAutoLanguage())) {
		return lintAuto(linterSource, text, language, options);
	}
	const other = installed ? await getOtherLanguageText() : 'check';
	return lintFixed(linterSource, text, language, other, options);
}

async function getAutoLanguage(): Promise<boolean> {
	const resp = await chrome.storage.local.get({ autoLanguage: false });
	return resp.autoLanguage === true;
}

async function getOtherLanguageText(): Promise<OtherLanguageText> {
	const { otherLanguageText } = await chrome.storage.local.get({ otherLanguageText: 'check' });
	return otherLanguageText === 'skip' || otherLanguageText === 'accept-words'
		? otherLanguageText
		: 'check';
}

/** The linters of the languages other than the set one, built when a text first needs them. */
const sideLinters = new Map<string, Promise<BuiltLinter>>();
/** The language of each reported lint that is not of the set language, by its context hash. */
const lintLanguages = new Map<string, string>();

const linterSource: LinterSource = {
	binary: () => createBinaryModuleFromUrl(chrome.runtime.getURL('./wasm/harper_wasm_bg.wasm')),
	installed: async () => (await listPlugins()).map((p) => p.id),
	linter: async (lang) => (lang === language ? linter : (await getSideLinter(lang)).linter),
};

function getSideLinter(lang: string): Promise<BuiltLinter> {
	let built = sideLinters.get(lang);
	if (built == null) {
		built = getDialect().then((dialect) => buildLinter(lang, dialect));
		sideLinters.set(lang, built);
		// Try again next time.
		built.catch(() => sideLinters.delete(lang));
	}
	return built;
}

/**
 * The linter of `lang`, the set language when not given. Call it once the linter is ready. From
 * within the `linterReady` chain that is so, and waiting for it there would never end.
 */
async function linterFor(lang = language): Promise<{ linter: Linter; language: string }> {
	if (lang === language) return { linter, language };
	const side = await getSideLinter(lang);
	// Without its plugin it is the English linter, and English settings would change instead.
	if (side.language !== lang) throw new Error(`The language plugin '${lang}' is not installed.`);
	return side;
}

async function getSideRuleLabels(lang: string): Promise<Record<string, string>> {
	return (await getSideLinter(lang)).ruleLabels;
}

function dropSideLinters() {
	const dropped = [...sideLinters.values()];
	sideLinters.clear();
	for (const built of dropped) {
		built.then(({ linter: side }) => side.dispose()).catch(() => {});
	}
}

// A side linter is configured when it is built, so a change of the settings drops it. The rules and
// the dialect of a plugin language are changed in its linter too, so it can stay.
chrome.storage.onChanged.addListener((changes, areaName) => {
	if (areaName !== 'local') {
		return;
	}
	if (changes.autoLanguage != null) {
		showLanguageOnIcon().catch((err) => console.error('Failed to show the language:', err));
	}
	const settings = ['language', 'dialect', 'userDictionary', WEIRPACKS_KEY];
	if (Object.keys(changes).some((key) => settings.includes(key))) {
		dropSideLinters();
	}
});

async function handleDetectLanguage(req: DetectLanguageRequest): Promise<DetectLanguageResponse> {
	await ensureLinterReady();
	const detected = (await getAutoLanguage())
		? await languageAtCursor(linterSource, req.text, req.cursor, language)
		: language;
	return { kind: 'detectLanguage', language: detected };
}

async function resetLinterIfPersistedStateWasCleared(): Promise<void> {
	if (!linterHasPersistedState) {
		return;
	}

	const stored = await chrome.storage.local.get(linterStorageKeys);
	const hasStoredLinterState = linterStorageKeys.some((key) => stored[key] !== undefined);
	if (!hasStoredLinterState) {
		await initializeLinter(await getDialect());
		linterHasPersistedState = false;
	}
}

async function shouldLintForRequest(
	req: LintRequest,
	sender?: chrome.runtime.MessageSender,
): Promise<boolean> {
	if (await enabledForDomain(req.domain)) {
		return true;
	}

	if (await isDomainSet(req.domain)) {
		return false;
	}

	const parentDomain = getParentDomain(sender);
	if (parentDomain == null || parentDomain === req.domain) {
		return false;
	}

	return await enabledForDomain(parentDomain);
}

function getParentDomain(sender?: chrome.runtime.MessageSender): string | null {
	const url = sender?.tab?.url;
	if (url == null) {
		return null;
	}

	try {
		return new URL(url).hostname;
	} catch {
		return null;
	}
}

async function handleGetConfig(req: GetConfigRequest): Promise<GetConfigResponse> {
	await ensureLinterReady();
	const { linter: of, language: lang } = await linterFor(req.language);
	return { kind: 'getConfig', config: await getLintConfig(of, lang) };
}

async function handleGetStructuredConfig(
	req: GetStructuredConfigRequest,
): Promise<GetStructuredConfigResponse> {
	await ensureLinterReady();
	const { linter: of } = await linterFor(req.language);
	return {
		kind: 'getStructuredConfig',
		config: JSON.parse(await of.getStructuredLintConfigJSON()),
	};
}

async function handleSetConfig(req: SetConfigRequest): Promise<UnitResponse> {
	await changeLintConfig(req.config, req.language);

	return createUnitResponse();
}

async function handleSetRuleEnabled(req: SetRuleEnabledRequest): Promise<UnitResponse> {
	await changeLintConfig({ [req.ruleId]: req.enabled }, lintLanguages.get(req.contextHash ?? ''));

	return createUnitResponse();
}

async function handleGetLanguage(req: GetLanguageRequest): Promise<GetLanguageResponse> {
	await ensureLinterReady();
	const { linter: of } = await linterFor(req.dialectsOf);
	const plugin = of instanceof PluginLinter ? of : null;
	const installed = await listPlugins();
	return {
		kind: 'getLanguage',
		language,
		auto: await getAutoLanguage(),
		installed,
		missing: await missingLanguage(installed),
		dialects: plugin == null ? [] : (await plugin.info()).dialects,
		dialect: plugin == null ? null : await plugin.getPluginDialect(),
	};
}

async function handleSetLanguage(req: SetLanguageRequest): Promise<UnitResponse> {
	// Lint requests wait on `linterReady`, so none of them reaches the old linter mid-switch.
	const switched = linterReady.then(() => setLanguage(req.language));
	linterReady = switched.catch((err) => console.error('Failed to switch language:', err));
	await switched;

	return createUnitResponse();
}

async function handleSetPluginDialect(req: SetPluginDialectRequest): Promise<UnitResponse> {
	// A plugin takes the dialect with each lint request, so the linter is not rebuilt. The dialect
	// is stored after the linter has it, so content scripts that re-lint on the change get it.
	const changed = linterReady.then(async () => {
		const { linter: of, language: lang } = await linterFor(req.language);
		if (!(of instanceof PluginLinter)) return;
		const { dialects } = await of.info();
		if (!dialects.some((d) => d.id === req.dialect)) {
			throw new Error(`The language '${lang}' has no dialect '${req.dialect}'.`);
		}
		await of.setPluginDialect(req.dialect);
		await chrome.storage.local.set({ [languageKey('dialect', lang)]: req.dialect });
	});
	linterReady = changed.catch((err) => console.error('Failed to set the dialect:', err));
	await changed;

	return createUnitResponse();
}

async function handleSetDialect(req: SetDialectRequest): Promise<UnitResponse> {
	// Every options page sends its dialect when it opens. Rebuilding the linter outside the
	// `linterReady` chain could run alongside a language switch, and the two builds then dispose
	// each other's linter; an unchanged dialect needs no rebuild at all.
	const changed = linterReady.then(async () => {
		if (req.dialect === (await getDialect())) return;
		if (language === 'en') {
			await setDialect(req.dialect);
		} else {
			// Only the English linter has it. It is a side linter now, dropped when this is stored.
			await chrome.storage.local.set({ dialect: req.dialect });
		}
	});
	linterReady = changed.catch((err) => console.error('Failed to set dialect:', err));
	await changed;

	return createUnitResponse();
}

async function handleGetDialect(_req: GetDialectRequest): Promise<GetDialectResponse> {
	return { kind: 'getDialect', dialect: await getDialect() };
}

async function handleGetIsolateEnglish(): Promise<GetIsolateEnglishResponse> {
	return { kind: 'getIsolateEnglish', isolateEnglish: await getIsolateEnglish() };
}

async function handleSetIsolateEnglish(req: SetIsolateEnglishRequest): Promise<UnitResponse> {
	await setIsolateEnglish(req.isolateEnglish);

	return createUnitResponse();
}

async function handleGetDelay(_req: GetDelayRequest): Promise<GetDelayResponse> {
	return { kind: 'getDelay', delay: await getDelay() };
}

async function handleSetDelay(req: SetDelayRequest): Promise<UnitResponse> {
	await setDelay(req.delay);

	return createUnitResponse();
}

/**
 * Reset the ignored suggestions of one language, or of every language, and acknowledge only after
 * the reset is saved.
 */
async function handleClearIgnoredLints(
	req: ClearIgnoredLintsRequest,
): Promise<ClearIgnoredLintsResponse> {
	try {
		await ensureLinterReady();
		const languages = new Set([req.language ?? language]);
		if (req.allLanguages) {
			for (const lang of sideLinters.keys()) languages.add(lang);
			for (const key of Object.keys(await chrome.storage.local.get())) {
				const [name, lang = 'en'] = key.split(':');
				if (name === 'ignoredLints') languages.add(lang);
			}
		}
		for (const lang of languages) await clearIgnoredLints(lang);
		return { kind: 'clearIgnoredLints', success: true };
	} catch (error) {
		console.error('Failed to clear ignored suggestions:', error);
		return { kind: 'clearIgnoredLints', success: false };
	}
}

async function handleIgnoreLint(req: IgnoreLintRequest): Promise<UnitResponse> {
	await ensureLinterReady();
	const { linter: of, language: lang } = await linterFor(lintLanguages.get(req.contextHash));
	await of.ignoreLintHash(BigInt(req.contextHash));
	await storeIgnoredLints(of, lang);

	return createUnitResponse();
}

async function handleGetDefaultStatus(): Promise<GetDefaultStatusResponse> {
	return {
		kind: 'getDefaultStatus',
		enabled: await enabledByDefault(),
	};
}

async function handleGetEnabledDomains(): Promise<GetEnabledDomainsResponse> {
	await defaultDomainsReady;
	const domains = [
		...new Set(
			(await getStoredDomainStatuses())
				.filter((domain) => domain.enabled)
				.map((domain) => stripWww(domain.domain)),
		),
	].sort();

	return { kind: 'getEnabledDomains', domains };
}

async function handleGetDomainStatus(
	req: GetDomainStatusRequest,
): Promise<GetDomainStatusResponse> {
	return {
		kind: 'getDomainStatus',
		domain: req.domain,
		enabled: await enabledForDomain(req.domain),
	};
}

async function handleGetConfiguredDomains(): Promise<GetConfiguredDomainsResponse> {
	await defaultDomainsReady;

	// Non-default overrides, deduped so a legacy `www.` key can't shadow the canonical one.
	const stored = await getStoredDomainStatuses();
	const bareStoredKeys = new Set(
		stored.map(({ domain }) => domain).filter((domain) => !domain.startsWith('www.')),
	);
	const customByDomain = new Map<string, boolean>();
	for (const { domain, enabled } of stored) {
		const normalized = stripWww(domain);
		if (isDefaultDomain(normalized)) {
			continue;
		}
		if (domain.startsWith('www.') && bareStoredKeys.has(normalized)) {
			continue;
		}
		if (!customByDomain.has(normalized)) {
			customByDomain.set(normalized, enabled);
		}
	}

	const defaultDomains = await Promise.all(
		defaultEnabledDomains.map(async (domain) => ({
			domain,
			enabled: await enabledForDomain(domain),
			isDefault: true,
		})),
	);

	const customDomains = [...customByDomain.entries()]
		.map(([domain, enabled]) => ({ domain, enabled, isDefault: false }))
		.sort((a, b) => a.domain.localeCompare(b.domain));

	return {
		kind: 'getConfiguredDomains',
		domains: [...defaultDomains, ...customDomains],
	};
}

async function handleSetDomainStatus(
	req: SetDomainStatusRequest,
): Promise<SetDomainStatusResponse> {
	await defaultDomainsReady;
	const changed = await setDomainEnable(req.domain, req.enabled, req.overrideValue);

	return { kind: 'setDomainStatus', changed };
}

async function handleSetDefaultDomainsStatus(
	req: SetDefaultDomainsStatusRequest,
): Promise<UnitResponse> {
	await defaultDomainsReady;
	await chrome.storage.local.set(
		Object.fromEntries(
			defaultEnabledDomains.map((domain) => [formatDomainKey(stripWww(domain)), req.enabled]),
		),
	);

	return createUnitResponse();
}

async function handleResetDomain(req: ResetDomainRequest): Promise<UnitResponse> {
	await defaultDomainsReady;
	const domain = stripWww(req.domain);
	await chrome.storage.local.remove([formatDomainKey(domain), formatDomainKey(`www.${domain}`)]);

	return createUnitResponse();
}

async function handleSetDefaultStatus(req: SetDefaultStatusRequest): Promise<UnitResponse> {
	await setDefaultEnable(req.enabled);

	return createUnitResponse();
}

async function handleGetLintDescriptions(
	req: GetLintDescriptionsRequest,
): Promise<GetLintDescriptionsResponse> {
	await ensureLinterReady();
	const { linter: of } = await linterFor(req.language);
	return {
		kind: 'getLintDescriptions',
		descriptions: await of.getLintDescriptionsHTML(),
	};
}

async function handleSetUserDictionary(req: SetUserDictionaryRequest): Promise<UnitResponse> {
	// Every options page sends the dictionary when it opens. Resetting it rebuilds the linter, so it
	// waits its turn in `linterReady` (a language switch may be under way) and is skipped when the
	// words are the same.
	const changed = linterReady.then(async () => {
		// The options page sends the words sorted.
		const stored = (await getUserDictionary()).toSorted();
		const words = req.words.toSorted();
		const same = stored.length === words.length && stored.every((w, i) => w === words[i]);
		if (!same) {
			await resetDictionary();
			await addToDictionary(req.words);
		}
	});
	linterReady = changed.catch((err) => console.error('Failed to set the user dictionary:', err));
	await changed;

	return createUnitResponse();
}

async function handleAddToUserDictionary(req: AddToUserDictionaryRequest): Promise<UnitResponse> {
	await ensureLinterReady();
	await addToDictionary(req.words);

	return createUnitResponse();
}

async function handleGetUserDictionary(): Promise<GetUserDictionaryResponse> {
	const dict = await getUserDictionary();

	return { kind: 'getUserDictionary', words: dict };
}

async function handleGetActivationKey(): Promise<GetActivationKeyResponse> {
	const key = await getActivationKey();

	return { kind: 'getActivationKey', key };
}

async function handleSetActivationKey(req: SetActivationKeyRequest): Promise<UnitResponse> {
	if (!Object.values(ActivationKey).includes(req.key)) {
		throw new Error(`Invalid activation key: ${req.key}`);
	}
	await setActivationKey(req.key);

	return createUnitResponse();
}

async function handleGetHotkey(): Promise<GetHotkeyResponse> {
	const hotkey = await getHotkey();

	return { kind: 'getHotkey', hotkey };
}

async function handleSetHotkey(req: SetHotkeyRequest): Promise<UnitResponse> {
	// Create a plain object to avoid proxy cloning issues
	const hotkey = {
		modifiers: [...req.hotkey.modifiers],
		key: req.hotkey.key,
	};
	await setHotkey(hotkey);

	return createUnitResponse();
}

async function handleOpenReportError(
	req: OpenReportErrorRequest,
	sender?: chrome.runtime.MessageSender,
): Promise<UnitResponse> {
	const popupState: PopupState = {
		page: 'report-error',
		example: req.example,
		rule_id: req.rule_id,
		feedback: req.feedback,
	};

	await chrome.storage.local.set({ popupState, reportTabId: sender?.tab?.id });

	if (chrome.action?.openPopup) {
		try {
			await chrome.action.openPopup();
		} catch (error) {
			console.error('Failed to open popup for report error', error);
		}
	}

	return createUnitResponse();
}

async function handlePostFormData(req: PostFormDataRequest): Promise<PostFormDataResponse> {
	if (transmitsNoData()) {
		return { kind: 'postFormData', success: false };
	}

	const formData = new FormData();
	for (const [key, value] of Object.entries(req.formData)) {
		formData.append(key, value);
	}

	try {
		const response = await fetch(req.url, {
			method: 'POST',
			body: formData,
		});

		return { kind: 'postFormData', success: response.ok };
	} catch (error) {
		console.error('Failed to post form data', error);
		return { kind: 'postFormData', success: false };
	}
}

/** Fingerprint the original archive bytes, not its filename or Base64 representation. */
async function hashWeirpack(bytes: BufferSource): Promise<string> {
	const digest = await crypto.subtle.digest('SHA-256', bytes);
	return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** Build the fields shared by both suggestion analytics requests. */
async function suggestionMetadata(
	ruleId: string,
	commit: string,
	context: unknown,
): Promise<FormData> {
	const packs = await getStoredWeirpacks();
	const hashes = await Promise.all(
		packs.map(({ bytesBase64 }) => hashWeirpack(base64ToBytes(bytesBase64))),
	);
	const body = new FormData();
	body.set('rule_id', ruleId);
	body.set('commit_hash', commit);
	body.set('weirpack_hashes', JSON.stringify(hashes.sort()));
	if (__SUGGESTION_FEEDBACK__?.includeContext && typeof context === 'string' && context.trim()) {
		body.set('context', context);
	}
	return body;
}

async function postSuggestionAnalytics(
	endpoint: 'suggestion-feedback' | 'suggestion-action',
	body: FormData,
): Promise<boolean> {
	const response = await fetch(`https://writewithharper.com/api/${endpoint}`, {
		method: 'POST',
		body,
		credentials: 'omit',
		redirect: 'error',
	});
	return response.ok;
}

async function handleSubmitSuggestionAction(
	req: SubmitSuggestionActionRequest,
): Promise<SubmitSuggestionActionResponse> {
	const kind = 'submitSuggestionAction';
	const { ruleId, action } = req;
	if (
		transmitsNoData() ||
		!__SUGGESTION_FEEDBACK__?.suggestionActionsEnabled ||
		typeof ruleId !== 'string' ||
		!ruleId.trim() ||
		!Object.values(SuggestionAction).includes(action)
	)
		return { kind, success: false };

	try {
		const body = await suggestionMetadata(ruleId, __SUGGESTION_FEEDBACK__.commit, req.context);
		body.set('action', action);
		return { kind, success: await postSuggestionAnalytics('suggestion-action', body) };
	} catch {
		return { kind, success: false };
	}
}

/** Send only the disclosed metadata and the feedback fields reviewed before submission. */
async function handleSubmitSuggestionFeedback(
	req: SubmitSuggestionFeedbackRequest,
): Promise<SubmitSuggestionFeedbackResponse> {
	const kind = 'submitSuggestionFeedback';
	const { ruleId, rating, comment } = req;
	if (
		transmitsNoData() ||
		!__SUGGESTION_FEEDBACK__?.starRatingOdds ||
		typeof ruleId !== 'string' ||
		!ruleId.trim() ||
		!Number.isInteger(rating) ||
		rating < 1 ||
		rating > 5 ||
		typeof comment !== 'string'
	)
		return { kind, success: false };

	try {
		const body = await suggestionMetadata(ruleId, __SUGGESTION_FEEDBACK__.commit, req.context);
		body.set('rating', String(rating));
		const trimmedComment = comment.trim();
		if (trimmedComment) body.set('comment', trimmedComment);
		return { kind, success: await postSuggestionAnalytics('suggestion-feedback', body) };
	} catch {
		return { kind, success: false };
	}
}

async function handleGetInstalledOn(_req: GetInstalledOnRequest): Promise<GetInstalledOnResponse> {
	await setInstalledOnIfMissing();
	return { kind: 'getInstalledOn', installedOn: await getInstalledOn() };
}

async function handleGetReviewed(_req: GetReviewedRequest): Promise<GetReviewedResponse> {
	return { kind: 'getReviewed', reviewed: await getReviewed() };
}

async function handleSetReviewed(req: SetReviewedRequest): Promise<UnitResponse> {
	await setReviewed(req.reviewed);
	return createUnitResponse();
}

async function handleGetWeirpacks(): Promise<GetWeirpacksResponse> {
	const stored = await getStoredWeirpacks();
	const weirpacks: WeirpackMeta[] = stored.map((item) => ({
		id: item.id,
		name: item.name,
		filename: item.filename,
		version: item.version,
		installedAt: item.installedAt,
	}));

	return { kind: 'getWeirpacks', weirpacks };
}

/**
 * Reports a failure in the response: a thrown error would leave the message unanswered, and the
 * options page would see only that the message channel closed.
 */
async function handleAddWeirpack(
	req: AddWeirpackRequest,
): Promise<{ kind: 'addWeirpack'; error: string | null }> {
	try {
		await addWeirpack(req);
		return { kind: 'addWeirpack', error: null };
	} catch (e) {
		return { kind: 'addWeirpack', error: e instanceof Error ? e.message : String(e) };
	}
}

async function addWeirpack(req: AddWeirpackRequest): Promise<void> {
	await ensureLinterReady();
	if (language !== 'en' && !(await getAutoLanguage())) {
		throw new Error('Weirpacks are rules for English. Switch the language to English to add one.');
	}
	const bytes = Uint8Array.from(req.bytes);
	const { linter: english } = await linterFor('en');
	const failures = await english.loadWeirpackFromBytes(bytes);
	if (failures !== undefined) {
		throw new Error(
			`This Weirpack has failing tests (${Object.keys(failures).length} rule(s) failed) and was not loaded.`,
		);
	}

	const manifest = unpackWeirpackBytes(bytes).manifest;
	const candidateName = manifest.name;
	const candidateVersion = manifest.version;
	const name =
		typeof candidateName === 'string' && candidateName.trim().length > 0
			? candidateName.trim()
			: req.filename;
	const version =
		typeof candidateVersion === 'string' && candidateVersion.trim().length > 0
			? candidateVersion.trim()
			: null;

	const current = await getStoredWeirpacks();
	current.push({
		id: createWeirpackId(),
		name,
		filename: req.filename,
		version,
		installedAt: new Date().toISOString(),
		bytesBase64: bytesToBase64(bytes),
	});
	await setStoredWeirpacks(current);
}

async function handleRemoveWeirpack(req: RemoveWeirpackRequest): Promise<UnitResponse> {
	await ensureLinterReady();
	const current = await getStoredWeirpacks();
	const next = current.filter((item) => item.id !== req.id);
	await setStoredWeirpacks(next);

	initializeLinter(await getDialect());
	return createUnitResponse();
}

let lintConfigChange: Promise<void> = Promise.resolve();

/**
 * Change some rules of one language, the set one when not given, in its linter and in permanent
 * storage. The changes go one by one, so that each starts from what the one before it stored: a
 * rule can be turned off next to a text while the options page is open.
 */
function changeLintConfig(changes: LintConfig, lang?: string): Promise<void> {
	const changed = lintConfigChange.then(async () => {
		await ensureLinterReady();
		const { linter: of, language: changedLanguage } = await linterFor(lang);
		await of.setLintConfig({ ...(await getLintConfig(of, changedLanguage)), ...changes });
		linterHasPersistedState = true;
		await chrome.storage.local.set({
			[languageKey('lintConfig', changedLanguage)]: await of.getLintConfigAsJSON(),
		});
	});
	lintConfigChange = changed.catch(() => {});
	return changed;
}

/** Get the lint configuration from permanent storage. */
async function getLintConfig(of: Linter, lang: string): Promise<LintConfig> {
	const current: LintConfig = JSON.parse(await of.getLintConfigAsJSON());
	const key = languageKey('lintConfig', lang);
	const { [key]: saved } = await chrome.storage.local.get({ [key]: '{}' });
	// Settings saved by an older version lack the rules added since, and those of a Weirpack added
	// since. List them too, as the linter has them, so every rule shows up in the options.
	const unset = Object.fromEntries(
		Object.keys(await of.getDefaultLintConfig()).map((rule) => [rule, null]),
	);
	return { ...unset, ...current, ...JSON.parse(saved) };
}

/**
 * Save the linter's ignored suggestions to permanent storage.
 *
 * Each language keeps its own list: the English linter and a language plugin hash suggestions
 * differently and store the hashes in different formats.
 */
async function storeIgnoredLints(of: Linter, lang: string): Promise<void> {
	linterHasPersistedState = true;
	await chrome.storage.local.set({
		[languageKey('ignoredLints', lang)]: await of.exportIgnoredLints(),
	});
}

/** Clear the ignored suggestions of `lang` in its linter, if it has one, and in storage. */
async function clearIgnoredLints(lang: string): Promise<void> {
	if (lang !== language && !sideLinters.has(lang)) {
		// Not worth loading the language for.
		await chrome.storage.local.remove(languageKey('ignoredLints', lang));
		return;
	}
	const { linter: of } = await linterFor(lang);
	await of.clearIgnoredLints();
	await storeIgnoredLints(of, lang);
}

/** Get the ignored lint state from permanent storage. */
async function getIgnoredLints(of: Linter, lang: string): Promise<string> {
	const key = languageKey('ignoredLints', lang);
	const resp = await chrome.storage.local.get([key, 'ignoredLints']);
	if (typeof resp[key] === 'string') return resp[key];

	// Builds before per-language lists kept a plugin's list under the plain key. Such a list is a
	// JSON array; the English list is an object. Take it over for this plugin language.
	if (lang !== 'en' && isPluginIgnoredLints(resp.ignoredLints)) {
		await chrome.storage.local.set({ [key]: resp.ignoredLints });
		return resp.ignoredLints;
	}

	return of.exportIgnoredLints();
}

function isPluginIgnoredLints(json: unknown): json is string {
	if (typeof json !== 'string') return false;
	try {
		return Array.isArray(JSON.parse(json));
	} catch {
		return false;
	}
}

/**
 * Load the stored ignored suggestions into the linter. A list the linter cannot read (left by an
 * older build) is skipped, so it cannot stop the linter, or a language switch, from coming up.
 */
async function loadIgnoredLints(of: Linter, lang: string): Promise<void> {
	const stored = await getIgnoredLints(of, lang);
	try {
		await of.importIgnoredLints(stored);
	} catch (err) {
		console.warn(
			`Harper: skipping stored ignored suggestions the '${lang}' linter cannot read:`,
			err,
		);
	}
}

async function getDialect(): Promise<Dialect> {
	const resp = await chrome.storage.local.get('dialect');

	// If user hasn't set a dialect, try to detect from browser language
	if (resp.dialect === undefined) {
		return detectBrowserDialect();
	}

	// Builds that listed whole languages as dialects stored values this build no longer knows
	// (Slovak was 12), and `Linter.new` throws on them. Drop such a value and start over.
	if (typeof Dialect[resp.dialect] !== 'string') {
		console.warn(
			`Harper: ignoring the stored dialect ${resp.dialect}, which this build does not know.`,
		);
		await chrome.storage.local.remove('dialect');
		return detectBrowserDialect();
	}

	return resp.dialect;
}

async function getIsolateEnglish(): Promise<boolean> {
	const resp = await chrome.storage.local.get({ isolateEnglish: false });
	return resp.isolateEnglish === true;
}

async function setIsolateEnglish(isolateEnglish: boolean): Promise<void> {
	await chrome.storage.local.set({ isolateEnglish });
}

async function getActivationKey(): Promise<ActivationKey> {
	const resp = await chrome.storage.local.get({
		activationKey: ActivationKey.Off,
	});
	return resp.activationKey;
}

async function getHotkey(): Promise<Hotkey> {
	const resp = await chrome.storage.local.get({
		hotkey: { modifiers: ['Ctrl'], key: 'e' },
	});
	return resp.hotkey;
}

async function setActivationKey(key: ActivationKey) {
	await chrome.storage.local.set({ activationKey: key });
}

async function setHotkey(hotkey: Hotkey) {
	await chrome.storage.local.set({ hotkey: hotkey });
}

type BuiltLinter = {
	linter: Linter;
	/** `en` if the plugin asked for is not installed. */
	language: string;
	ruleLabels: Record<string, string>;
};

/** A linter for `lang`, set up as the user configured that language. */
async function buildLinter(
	lang: string,
	dialect: Dialect,
	created?: (linter: Linter, language: string) => void,
): Promise<BuiltLinter> {
	const plugin = lang === 'en' ? null : await getPluginSource(lang);
	if (lang !== 'en' && plugin == null) {
		console.warn(`Harper: the language plugin '${lang}' is not installed; using English.`);
		lang = 'en';
	}

	let built: Linter;
	if (plugin != null) {
		built = new PluginLinter({ plugin });
	} else {
		built = new LocalLinter({
			binary: createBinaryModuleFromUrl(chrome.runtime.getURL('./wasm/harper_wasm_bg.wasm')),
			dialect,
		});
	}

	created?.(built, lang);

	let labels: Record<string, string> = {};
	if (built instanceof PluginLinter) {
		await built.setPluginDialect(await getPluginDialect(built, lang));
		labels = await built.getRuleLabels();
	}

	await Promise.all([
		loadIgnoredLints(built, lang),
		getUserDictionary().then((u) => built.importWords(u)),
		// Weirpacks are Weir rules for English. Loading one turns its rules on, and setting the rules
		// replaces them all, so the Weirpacks come first.
		(lang === 'en' ? loadStoredWeirpacksIntoLinter(built) : Promise.resolve())
			.then(() => getLintConfig(built, lang))
			.then((c) => built.setLintConfig(c)),
	]);

	await built.setup();
	return { linter: built, language: lang, ruleLabels: labels };
}

async function initializeLinter(dialect: Dialect) {
	if (linter != null) {
		linter.dispose();
	}
	dropSideLinters();

	ruleLabels = {};
	// Requests that do not wait for `linterReady` must see the new linter while it is being set up,
	// not the disposed one.
	({ ruleLabels } = await buildLinter(language, dialect, (built, lang) => {
		linter = built;
		language = lang;
	}));
	await showLanguageOnIcon().catch((err) => console.error('Failed to show the language:', err));
}

/**
 * Show the active language on the toolbar button, so it can be seen where no label is shown next
 * to the field (Thunderbird's compose window). With English only there is nothing to tell apart.
 * A stored language without its plugin is marked, so falling back to English does not go unnoticed.
 */
async function showLanguageOnIcon(): Promise<void> {
	if (chrome.action?.setBadgeText == null) {
		return;
	}

	const installed = await listPlugins();
	const name =
		language === 'en' ? 'English' : (installed.find((p) => p.id === language)?.name ?? language);
	const auto = installed.length > 0 && (await getAutoLanguage());
	// A globe, as the button cuts off anything longer than three letters.
	const code = auto ? '\u{1F310}' : language.toUpperCase();
	await chrome.action.setBadgeText({ text: installed.length === 0 ? '' : code });
	// The blue globe is hard to see on the grey that the codes have.
	await chrome.action.setBadgeBackgroundColor({ color: auto ? '#ffffff' : '#4b5563' });
	const manifest = chrome.runtime.getManifest();
	const title = manifest.action?.default_title ?? manifest.name;
	const shown = auto ? `automatic (${name} for short text)` : name;
	await chrome.action.setTitle({ title: installed.length === 0 ? title : `Harper: ${shown}` });

	const missing = await missingLanguage(installed);
	if (missing != null) {
		await chrome.action.setBadgeText({ text: '!' });
		await chrome.action.setBadgeBackgroundColor({ color: '#b45309' });
		await chrome.action.setTitle({
			title: `Harper: the language plugin '${missing}' is not installed; checking English`,
		});
	}
}

/** The stored language if no plugin for it is installed, or else `null`. */
async function missingLanguage(installed: { id: string }[]): Promise<string | null> {
	const { language: stored } = await chrome.storage.local.get({ language: null });
	if (typeof stored !== 'string' || stored === 'en') return null;
	return installed.some((p) => p.id === stored) ? null : stored;
}

/**
 * The stored dialect of the plugin's language if the plugin still has it, else the plugin's
 * default, else its first dialect; `null` for a plugin without dialects.
 */
async function getPluginDialect(plugin: PluginLinter, lang = language): Promise<string | null> {
	const { dialects, default_dialect } = await plugin.info();
	const key = languageKey('dialect', lang);
	const stored = (await chrome.storage.local.get(key))[key];
	const known = (id: unknown) => dialects.some((d) => d.id === id);
	if (known(stored)) return stored as string;
	if (known(default_dialect)) return default_dialect;
	return dialects[0]?.id ?? null;
}

/** The storage key for a per-language setting: English keeps the plain name. */
function languageKey(name: string, lang = language): string {
	return lang === 'en' ? name : `${name}:${lang}`;
}

/**
 * The language to start with: the one stored, or else the package's default language
 * (`plugins/index.json`, English unless set) in a new profile. A profile that has run Harper
 * before (`installedOn` is set) and has no language stored was checking English, and keeps it.
 * Read it before `setInstalledOnIfMissing`.
 */
async function getStartLanguage(): Promise<{ language: string; stored: boolean }> {
	const resp = await chrome.storage.local.get({ language: null, installedOn: null });
	if (typeof resp.language === 'string') return { language: resp.language, stored: true };
	const isNew = resp.installedOn == null;
	return { language: isNew ? (await readBundleIndex()).defaultLanguage : 'en', stored: false };
}

/**
 * Switch the linter first and store the language after, so content scripts that re-lint on the
 * storage change get lints in the new language. Call it from within the `linterReady` chain.
 */
async function setLanguage(next: string): Promise<void> {
	linterHasPersistedState = true;
	language = next;
	await initializeLinter(await getDialect());
	// `initializeLinter` falls back to English when the plugin is missing.
	await chrome.storage.local.set({ language });
}

async function setDialect(dialect: Dialect) {
	linterHasPersistedState = true;
	await chrome.storage.local.set({ dialect });
	await initializeLinter(dialect);
}

async function setDelay(delay: number) {
	const normalizedDelay = Number.isFinite(delay) ? Math.max(0, Math.trunc(delay)) : 0;
	await chrome.storage.local.set({ delay: normalizedDelay });
}

async function getDelay(): Promise<number> {
	const resp = await chrome.storage.local.get({ delay: 0 });
	const { delay } = resp;

	return typeof delay === 'number' && Number.isFinite(delay) && delay >= 0 ? delay : 0;
}

/** Format the key to be used in local storage to store domain status. */
function formatDomainKey(domain: string): string {
	return `domainStatus ${domain}`;
}

/** Storage keys use `www.`-stripped hostnames. */
function stripWww(domain: string): string {
	return domain.replace(/^www\./, '');
}

async function getStoredDomainStatuses(): Promise<Array<{ domain: string; enabled: boolean }>> {
	const all = await chrome.storage.local.get();
	const prefix = formatDomainKey(''); // yields 'domainStatus '

	return Object.entries(all)
		.filter(([key, value]) => typeof value === 'boolean' && key.startsWith(prefix))
		.map(([key, enabled]) => ({
			domain: key.substring(prefix.length),
			enabled: enabled as boolean,
		}))
		.sort((a, b) => a.domain.localeCompare(b.domain));
}

/**
 * Try the canonical key first, then the legacy `www.` key, for either hostname.
 */
function getDomainLookupCandidates(domain: string): string[] {
	const bare = stripWww(domain);
	return [bare, `www.${bare}`];
}

/** True if the domain is a bundled default or a `www.`-stripped alias of one. */
function isDefaultDomain(domain: string): boolean {
	const bare = stripWww(domain);
	return defaultEnabledDomainSet.has(bare) || defaultEnabledDomainSet.has(`www.${bare}`);
}

/**
 * Looks up a domain-specific enable/disable setting in local storage.
 * The lookup is normalized through `getDomainLookupCandidates` so we can try
 * both the exact hostname and a `www.`-stripped variant when sites are stored
 * under either form. Returns `undefined` when no stored override exists.
 */
async function getStoredDomainStatus(domain: string): Promise<boolean | undefined> {
	const candidates = getDomainLookupCandidates(domain);
	const response = await chrome.storage.local.get(candidates.map(formatDomainKey));

	for (const candidate of candidates) {
		const value = response[formatDomainKey(candidate)];
		if (typeof value === 'boolean') {
			return value;
		}
	}

	return undefined;
}

/** Check if Harper has been enabled for a given domain. */
async function enabledForDomain(domain: string): Promise<boolean> {
	const stored = await getStoredDomainStatus(domain);
	if (stored !== undefined) {
		return stored;
	}

	if (isDefaultDomain(domain)) {
		return true;
	}

	return await enabledByDefault();
}

/** Set whether Harper is enabled for a given domain.
 *
 * @param overrideValue dictates whether this should override a previous setting.
 * @returns whether the effective enable/disable state changed.
 * */
async function setDomainEnable(
	domain: string,
	status: boolean,
	overrideValue = true,
): Promise<boolean> {
	let shouldSet = !(await isDomainSet(domain));

	if (overrideValue) {
		shouldSet = true;
	}

	if (!shouldSet) {
		return false;
	}

	const changed = (await enabledForDomain(domain)) !== status;
	await chrome.storage.local.set({ [formatDomainKey(stripWww(domain))]: status });

	return changed;
}

/** Set whether Harper is enabled by default. */
async function setDefaultEnable(status: boolean) {
	await chrome.storage.local.set({ defaultEnable: status });
}

/** Check if Harper has been enabled by default. */
async function enabledByDefault(): Promise<boolean> {
	const req = await chrome.storage.local.get({ defaultEnable: false });
	return req.defaultEnable;
}

/** Check whether Harper's state has been set for a given domain. */
async function isDomainSet(domain: string): Promise<boolean> {
	return (await getStoredDomainStatus(domain)) !== undefined;
}

/** Reset the persistent user dictionary. */
async function resetDictionary(): Promise<void> {
	await mergeLanguageDictionaries();
	await chrome.storage.local.set({ userDictionary: null });

	await initializeLinter(await getDialect());
}

/** Add words to the persistent user dictionary. */
async function addToDictionary(words: string[]): Promise<void> {
	const exported = [...new Set([...(await linter.exportWords()), ...words])];
	linterHasPersistedState = true;

	await Promise.all([
		linter.importWords(exported),
		chrome.storage.local.set({ userDictionary: exported }),
	]);
}

/** Grab the user dictionary from persistent storage. It is shared by all languages. */
async function getUserDictionary(): Promise<string[]> {
	await mergeLanguageDictionaries();
	const resp = await chrome.storage.local.get({ userDictionary: [] });
	// `resetDictionary` stores null, which the default above does not replace.
	return resp.userDictionary ?? [];
}

let languageDictionariesMerged: Promise<void> | undefined;

/**
 * Earlier builds kept a dictionary for each language plugin under `userDictionary:<language>`.
 * Move those words into the shared dictionary once, so nothing added before is lost.
 */
function mergeLanguageDictionaries(): Promise<void> {
	languageDictionariesMerged ??= (async () => {
		const stored = await chrome.storage.local.get(null);
		const keys = Object.keys(stored).filter((key) => key.startsWith('userDictionary:'));
		if (keys.length === 0) {
			return;
		}
		const words = [stored.userDictionary, ...keys.map((key) => stored[key])].flatMap((list) =>
			Array.isArray(list) ? list : [],
		);
		await chrome.storage.local.set({ userDictionary: [...new Set(words)] });
		await chrome.storage.local.remove(keys);
	})().catch((err) => {
		console.error('Failed to merge the dictionaries of the languages:', err);
		languageDictionariesMerged = undefined;
	});
	return languageDictionariesMerged;
}

/** Record the date the extension was installed, if it's missing. */
async function setInstalledOnIfMissing(): Promise<void> {
	const current = await getInstalledOn();
	if (current !== null) {
		return;
	}

	const installedOn = new Date().toISOString();
	await chrome.storage.local.set({ installedOn });
}

async function getInstalledOn(): Promise<string | null> {
	const resp = await chrome.storage.local.get({ installedOn: null });
	return resp.installedOn;
}

async function getReviewed(): Promise<boolean> {
	const resp = await chrome.storage.local.get({ reviewed: false });
	return Boolean(resp.reviewed);
}

async function setReviewed(reviewed: boolean): Promise<void> {
	await chrome.storage.local.set({ reviewed });
}

type StoredWeirpack = WeirpackMeta & {
	bytesBase64: string;
};

function createWeirpackId(): string {
	return crypto.randomUUID?.() ?? `${Date.now()}-${Math.random()}`;
}

function bytesToBase64(bytes: Uint8Array): string {
	let binary = '';
	for (const byte of bytes) {
		binary += String.fromCharCode(byte);
	}
	return btoa(binary);
}

function base64ToBytes(encoded: string) {
	const binary = atob(encoded);
	const bytes = new Uint8Array(binary.length);
	for (let i = 0; i < binary.length; i++) {
		bytes[i] = binary.charCodeAt(i);
	}
	return bytes;
}

async function setStoredWeirpacks(weirpacks: StoredWeirpack[]): Promise<void> {
	linterHasPersistedState = true;
	await chrome.storage.local.set({ [WEIRPACKS_KEY]: weirpacks });
}

async function getStoredWeirpacks(): Promise<StoredWeirpack[]> {
	const response = await chrome.storage.local.get({
		[WEIRPACKS_KEY]: [] as StoredWeirpack[],
	});
	const value = response[WEIRPACKS_KEY];
	return Array.isArray(value) ? value : [];
}

async function loadStoredWeirpacksIntoLinter(of: Linter): Promise<void> {
	const weirpacks = await getStoredWeirpacks();
	for (const weirpack of weirpacks) {
		try {
			const failures = await of.loadWeirpackFromBytes(base64ToBytes(weirpack.bytesBase64));
			if (failures !== undefined) {
				console.error(`Stored Weirpack ${weirpack.name} failed tests`, failures);
			}
		} catch (error) {
			console.error(`Failed to load stored Weirpack ${weirpack.name}`, error);
		}
	}
}
