import type {
	Dialect,
	LintConfig,
	LintOptions,
	PluginDialectInfo,
	StructuredLintConfig,
} from 'harper.js';
import type { SuggestionAction, UnpackedLintGroups } from 'lint-framework';
import { LRUCache } from 'lru-cache';
import type { InstalledPlugin } from './pluginStore';
import type {
	ActivationKey,
	DomainStatus,
	Hotkey,
	SetDomainStatusResponse,
	SubmitSuggestionActionRequest,
	SubmitSuggestionFeedbackRequest,
	SubmitSuggestionFeedbackResponse,
	WeirpackMeta,
} from './protocol';

export default class ProtocolClient {
	private static readonly lintCache = new LRUCache<string, Promise<UnpackedLintGroups>>({
		max: 5000,
		ttl: 60_000,
		ttlAutopurge: true,
	});

	private static cacheKey(text: string, domain: string, options?: LintOptions): string {
		return JSON.stringify([
			domain,
			text,
			options?.language ?? 'markdown',
			options?.forceAllHeadings ?? false,
			options?.regex_mask ?? null,
			options?.dedup ?? true,
			options?.isolateEnglish ?? false,
		]);
	}

	public static async lint(
		text: string,
		domain: string,
		options?: LintOptions,
	): Promise<UnpackedLintGroups> {
		const key = this.cacheKey(text, domain, options);
		let p = this.lintCache.get(key);
		if (!p) {
			p = chrome.runtime.sendMessage({ kind: 'lint', text, domain, options }).then((r) => {
				// The background leaves the checked text out of each lint (see `handleLint`).
				const groups = r.lints as UnpackedLintGroups;
				for (const lints of Object.values(groups)) {
					for (const lint of lints) {
						lint.source = text;
					}
				}
				return groups;
			});
			this.lintCache.set(key, p);
		}
		return p;
	}

	/** Forget cached lint results, because a setting that changes them was updated. */
	public static clearLintCache(): void {
		this.lintCache.clear();
	}

	/**
	 * Wake the background so the browser does not suspend it while a page is open.
	 * Deliberately bypasses `lintCache`: a cached ping would reach the background
	 * only once per cache TTL, which is longer than the browser's idle timeout.
	 */
	public static async keepAlive(): Promise<void> {
		await chrome.runtime.sendMessage({
			kind: 'lint',
			text: '',
			domain: 'example.com',
			options: {},
		});
	}

	/** The rules of `language`, the set language when not given. */
	public static async getLintConfig(language?: string): Promise<LintConfig> {
		return (await chrome.runtime.sendMessage({ kind: 'getConfig', language })).config;
	}

	public static async getStructuredLintConfig(language?: string): Promise<StructuredLintConfig> {
		return (await chrome.runtime.sendMessage({ kind: 'getStructuredConfig', language })).config;
	}

	/** Change these rules of `language`, the set language when not given, and no others. */
	public static async setLintConfig(changes: LintConfig, language?: string): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setConfig', config: changes, language });
	}

	/** `contextHash` of the finding the rule is changed from: with more than one language in a
	 * text, the rule is that of the finding's language. */
	public static async setRuleEnabled(
		ruleId: string,
		enabled: boolean,
		contextHash?: string,
	): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setRuleEnabled', ruleId, enabled, contextHash });
	}

	public static async getLintDescriptions(language?: string): Promise<Record<string, string>> {
		return (await chrome.runtime.sendMessage({ kind: 'getLintDescriptions', language }))
			.descriptions;
	}

	public static async getDialect(): Promise<Dialect> {
		return (await chrome.runtime.sendMessage({ kind: 'getDialect' })).dialect;
	}

	public static async setDialect(dialect: Dialect): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setDialect', dialect });
	}

	/**
	 * The language being checked (`en` or a plugin id) and the language plugins installed, with the
	 * dialects of `dialectsOf`, the language being checked when not given.
	 */
	public static async getLanguage(dialectsOf?: string): Promise<{
		language: string;
		auto: boolean;
		installed: InstalledPlugin[];
		missing: string | null;
		dialects: PluginDialectInfo[];
		dialect: string | null;
	}> {
		const { language, auto, installed, missing, dialects, dialect } =
			await chrome.runtime.sendMessage({
				kind: 'getLanguage',
				dialectsOf,
			});
		return {
			language,
			auto: auto === true,
			installed,
			missing: missing ?? null,
			dialects: dialects ?? [],
			dialect: dialect ?? null,
		};
	}

	/**
	 * The language of the sentence at `cursor` of `text`, the set one unless `auto` is on, or null
	 * when it is not installed.
	 */
	public static async detectLanguage(text: string, cursor: number): Promise<string | null> {
		return (await chrome.runtime.sendMessage({ kind: 'detectLanguage', text, cursor })).language;
	}

	public static async setPluginDialect(dialect: string, language?: string): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setPluginDialect', dialect, language });
	}

	public static async setLanguage(language: string): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setLanguage', language });
	}

	public static async getIsolateEnglish(): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'getIsolateEnglish' })).isolateEnglish;
	}

	public static async setIsolateEnglish(isolateEnglish: boolean): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setIsolateEnglish', isolateEnglish });
	}

	/** Read whether pointer hover should open suggestion popups. */
	public static async getOpenSuggestionsOnHover(): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'getOpenSuggestionsOnHover' })).enabled;
	}

	/** Persist the optional hover behavior for all extension tabs. */
	public static async setOpenSuggestionsOnHover(enabled: boolean): Promise<void> {
		await chrome.runtime.sendMessage({ kind: 'setOpenSuggestionsOnHover', enabled });
	}

	public static async getDelay(): Promise<number> {
		return (await chrome.runtime.sendMessage({ kind: 'getDelay' })).delay;
	}

	public static async setDelay(delay: number): Promise<void> {
		await chrome.runtime.sendMessage({ kind: 'setDelay', delay });
	}

	public static async getDomainEnabled(domain: string): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'getDomainStatus', domain })).enabled;
	}

	/** Set whether Harper is enabled for a given domain.
	 *
	 * @param overrideValue dictates whether this should override a previous setting.
	 * */
	public static async setDomainEnabled(
		domain: string,
		enabled: boolean,
		overrideValue = true,
	): Promise<void> {
		const response = (await chrome.runtime.sendMessage({
			kind: 'setDomainStatus',
			enabled,
			domain,
			overrideValue,
		})) as SetDomainStatusResponse;

		if (response.changed) {
			this.lintCache.clear();
		}
	}

	public static async getConfiguredDomains(): Promise<DomainStatus[]> {
		return (await chrome.runtime.sendMessage({ kind: 'getConfiguredDomains' })).domains;
	}

	public static async setDefaultDomainsEnabled(enabled: boolean): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setDefaultDomainsStatus', enabled });
	}

	public static async resetDomain(domain: string): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'resetDomain', domain });
	}

	public static async getDefaultEnabled(): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'getDefaultStatus' })).enabled;
	}

	public static async getEnabledDomains(): Promise<string[]> {
		return (await chrome.runtime.sendMessage({ kind: 'getEnabledDomains' })).domains;
	}

	public static async setDefaultEnabled(enabled: boolean): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setDefaultStatus', enabled });
	}

	public static async getActivationKey(): Promise<ActivationKey> {
		return (await chrome.runtime.sendMessage({ kind: 'getActivationKey' })).key;
	}

	public static async getHotkey(): Promise<Hotkey> {
		return (await chrome.runtime.sendMessage({ kind: 'getHotkey' })).hotkey;
	}

	public static async setHotkey(hotkey: Hotkey): Promise<void> {
		const modifiers = hotkey.modifiers;
		const hotkeyCopy = {
			modifiers: [...modifiers], // Create a new array
			key: hotkey.key,
		};
		await chrome.runtime.sendMessage({ kind: 'setHotkey', hotkey: hotkeyCopy });
	}

	public static async setActivationKey(key: ActivationKey): Promise<void> {
		await chrome.runtime.sendMessage({ kind: 'setActivationKey', key });
	}

	public static async addToUserDictionary(words: string[]): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'addToUserDictionary', words });
	}

	public static async setUserDictionary(words: string[]): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'setUserDictionary', words });
	}

	public static async getUserDictionary(): Promise<string[]> {
		return (await chrome.runtime.sendMessage({ kind: 'getUserDictionary' })).words;
	}

	public static async getInstalledOn(): Promise<string | null> {
		return (await chrome.runtime.sendMessage({ kind: 'getInstalledOn' })).installedOn;
	}

	public static async getReviewed(): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'getReviewed' })).reviewed;
	}

	public static async setReviewed(reviewed: boolean): Promise<void> {
		await chrome.runtime.sendMessage({ kind: 'setReviewed', reviewed });
	}

	/**
	 * Clear and persist ignored suggestions for all websites, in `language` or, when not given, in
	 * every language. Open pages may need a reload.
	 */
	public static async clearIgnoredLints(language?: string): Promise<void> {
		const response = await chrome.runtime.sendMessage({
			kind: 'clearIgnoredLints',
			language,
			allLanguages: language == null,
		});
		if (response?.kind !== 'clearIgnoredLints' || !response.success) {
			throw new Error('Could not clear ignored suggestions. Please try again.');
		}
	}

	public static async ignoreHash(hash: string): Promise<void> {
		await chrome.runtime.sendMessage({ kind: 'ignoreLint', contextHash: hash });
		this.lintCache.clear();
	}

	public static async openReportError(
		example: string,
		ruleId: string,
		feedback: string,
	): Promise<void> {
		await chrome.runtime.sendMessage({
			kind: 'openReportError',
			example,
			rule_id: ruleId,
			feedback,
		});
	}

	public static async openOptions(): Promise<void> {
		// Use background to open options to support content scripts reliably
		await chrome.runtime.sendMessage({ kind: 'openOptions' });
	}

	public static async postFormData(
		url: string,
		formData: Record<string, string>,
	): Promise<boolean> {
		return (await chrome.runtime.sendMessage({ kind: 'postFormData', url, formData })).success;
	}

	public static async submitSuggestionAction(
		ruleId: string,
		action: SuggestionAction,
		context?: string,
	): Promise<void> {
		const request: SubmitSuggestionActionRequest = {
			kind: 'submitSuggestionAction',
			ruleId,
			action,
			context,
		};
		await chrome.runtime.sendMessage(request);
	}

	public static async submitSuggestionFeedback(
		ruleId: string,
		rating: number,
		comment: string,
		context?: string,
	): Promise<boolean> {
		const request: SubmitSuggestionFeedbackRequest = {
			kind: 'submitSuggestionFeedback',
			ruleId,
			rating,
			comment,
			context,
		};
		const response: SubmitSuggestionFeedbackResponse = await chrome.runtime.sendMessage(request);
		return response?.success === true;
	}

	public static async getWeirpacks(): Promise<WeirpackMeta[]> {
		return (await chrome.runtime.sendMessage({ kind: 'getWeirpacks' })).weirpacks;
	}

	public static async addWeirpack(filename: string, bytes: Uint8Array): Promise<void> {
		this.lintCache.clear();
		const response = await chrome.runtime.sendMessage({
			kind: 'addWeirpack',
			filename,
			bytes: Array.from(bytes),
		});
		if (response?.error) {
			throw new Error(response.error);
		}
	}

	public static async removeWeirpack(id: string): Promise<void> {
		this.lintCache.clear();
		await chrome.runtime.sendMessage({ kind: 'removeWeirpack', id });
	}
}
