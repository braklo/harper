import type {
	Dialect,
	LintConfig,
	LintOptions,
	PluginDialectInfo,
	StructuredLintConfig,
} from 'harper.js';
import type { SuggestionAction, UnpackedLintGroups } from 'lint-framework';
import type { InstalledPlugin } from './pluginStore';

export type Request =
	| LintRequest
	| GetConfigRequest
	| GetStructuredConfigRequest
	| SetConfigRequest
	| SetRuleEnabledRequest
	| GetLintDescriptionsRequest
	| SetDialectRequest
	| GetDialectRequest
	| GetLanguageRequest
	| DetectLanguageRequest
	| SetLanguageRequest
	| SetPluginDialectRequest
	| GetIsolateEnglishRequest
	| SetIsolateEnglishRequest
	| GetOpenSuggestionsOnHoverRequest
	| SetOpenSuggestionsOnHoverRequest
	| GetDelayRequest
	| SetDelayRequest
	| SetDomainStatusRequest
	| GetConfiguredDomainsRequest
	| SetDefaultDomainsStatusRequest
	| ResetDomainRequest
	| SetDefaultStatusRequest
	| GetDomainStatusRequest
	| GetDefaultStatusRequest
	| GetEnabledDomainsRequest
	| AddToUserDictionaryRequest
	| SetUserDictionaryRequest
	| IgnoreLintRequest
	| ClearIgnoredLintsRequest
	| GetUserDictionaryRequest
	| GetActivationKeyRequest
	| SetActivationKeyRequest
	| GetHotkeyRequest
	| SetHotkeyRequest
	| OpenOptionsRequest
	| GetInstalledOnRequest
	| GetReviewedRequest
	| SetReviewedRequest
	| OpenReportErrorRequest
	| PostFormDataRequest
	| SubmitSuggestionActionRequest
	| SubmitSuggestionFeedbackRequest
	| GetWeirpacksRequest
	| AddWeirpackRequest
	| RemoveWeirpackRequest;

export type Response =
	| DetectLanguageResponse
	| LintResponse
	| GetConfigResponse
	| GetStructuredConfigResponse
	| UnitResponse
	| AddWeirpackResponse
	| ClearIgnoredLintsResponse
	| GetLintDescriptionsResponse
	| GetDialectResponse
	| GetLanguageResponse
	| GetIsolateEnglishResponse
	| GetOpenSuggestionsOnHoverResponse
	| GetDelayResponse
	| GetDomainStatusResponse
	| SetDomainStatusResponse
	| GetConfiguredDomainsResponse
	| GetDefaultStatusResponse
	| GetEnabledDomainsResponse
	| GetUserDictionaryResponse
	| GetHotkeyResponse
	| GetActivationKeyResponse
	| GetInstalledOnResponse
	| GetReviewedResponse
	| PostFormDataResponse
	| SubmitSuggestionActionResponse
	| SubmitSuggestionFeedbackResponse
	| GetWeirpacksResponse;

export type LintRequest = {
	kind: 'lint';
	domain: string;
	text: string;
	options?: LintOptions;
};

export type LintResponse = {
	kind: 'lints';
	lints: UnpackedLintGroups;
};

/** The rules of `language`, the set language when not given. */
export type GetConfigRequest = {
	kind: 'getConfig';
	language?: string;
};

export type GetConfigResponse = {
	kind: 'getConfig';
	config: LintConfig;
};

export type GetStructuredConfigRequest = {
	kind: 'getStructuredConfig';
	language?: string;
};

export type GetStructuredConfigResponse = {
	kind: 'getStructuredConfig';
	config: StructuredLintConfig;
};

/** Change the rules in `config` for `language`; rules that are not in it stay as they are. */
export type SetConfigRequest = {
	kind: 'setConfig';
	config: LintConfig;
	language?: string;
};

export type SetRuleEnabledRequest = {
	kind: 'setRuleEnabled';
	ruleId: string;
	enabled: boolean;
	contextHash?: string;
};

export type SetDialectRequest = {
	kind: 'setDialect';
	dialect: Dialect;
};

export type GetLanguageRequest = {
	kind: 'getLanguage';
	/** The language whose dialects to return, the set language when not given. */
	dialectsOf?: string;
};

/** The language of the sentence at `cursor` (UTF-16 units) of the text of a field. */
export type DetectLanguageRequest = {
	kind: 'detectLanguage';
	text: string;
	cursor: number;
};

export type DetectLanguageResponse = {
	kind: 'detectLanguage';
	/**
	 * `en` or a plugin id; the set language when `auto` is off. Null when the sentence is in a
	 * language that is not installed.
	 */
	language: string | null;
};

export type GetLanguageResponse = {
	kind: 'getLanguage';
	/** The set language: `en`, or the id of a language plugin. With `auto`, the one assumed for a
	 * text too short to tell. */
	language: string;
	/** Whether each sentence is checked in its own language. */
	auto: boolean;
	/** The language plugins installed in this browser. */
	installed: InstalledPlugin[];
	/** The stored language when no plugin for it is installed, so English is checked instead. */
	missing: string | null;
	/** The dialects of the language asked for; empty for English and for a plugin without dialects
	 * (English dialects are `getDialect`'s). */
	dialects: PluginDialectInfo[];
	/** The id of the dialect chosen for it, one of `dialects`; `null` when there are none. */
	dialect: string | null;
};

export type SetLanguageRequest = {
	kind: 'setLanguage';
	language: string;
};

/** Check `language`, the set language when not given, in its plugin's dialect with this id. */
export type SetPluginDialectRequest = {
	kind: 'setPluginDialect';
	dialect: string;
	language?: string;
};

export type GetOpenSuggestionsOnHoverRequest = {
	kind: 'getOpenSuggestionsOnHover';
};

export type SetOpenSuggestionsOnHoverRequest = {
	kind: 'setOpenSuggestionsOnHover';
	enabled: boolean;
};

export type GetOpenSuggestionsOnHoverResponse = {
	kind: 'getOpenSuggestionsOnHover';
	enabled: boolean;
};

export type GetDelayRequest = {
	kind: 'getDelay';
};

export type GetDelayResponse = {
	kind: 'getDelay';
	delay: number;
};

export type SetDelayRequest = {
	kind: 'setDelay';
	delay: number;
};

export type GetLintDescriptionsRequest = {
	kind: 'getLintDescriptions';
	language?: string;
};

export type GetLintDescriptionsResponse = {
	kind: 'getLintDescriptions';
	descriptions: Record<string, string>;
};

export type GetDialectRequest = {
	kind: 'getDialect';
};

export type GetDialectResponse = {
	kind: 'getDialect';
	dialect: Dialect;
};

export type GetIsolateEnglishRequest = {
	kind: 'getIsolateEnglish';
};

export type GetIsolateEnglishResponse = {
	kind: 'getIsolateEnglish';
	isolateEnglish: boolean;
};

export type SetIsolateEnglishRequest = {
	kind: 'setIsolateEnglish';
	isolateEnglish: boolean;
};

export type GetDomainStatusRequest = {
	kind: 'getDomainStatus';
	domain: string;
};

export type GetDomainStatusResponse = {
	kind: 'getDomainStatus';
	domain: string;
	enabled: boolean;
};

export type DomainStatus = {
	domain: string;
	enabled: boolean;
	isDefault: boolean;
};

export type GetConfiguredDomainsRequest = {
	kind: 'getConfiguredDomains';
};

export type GetConfiguredDomainsResponse = {
	kind: 'getConfiguredDomains';
	domains: DomainStatus[];
};

export type GetDefaultStatusRequest = {
	kind: 'getDefaultStatus';
};

export type GetDefaultStatusResponse = {
	kind: 'getDefaultStatus';
	enabled: boolean;
};

export type GetEnabledDomainsRequest = {
	kind: 'getEnabledDomains';
};

export type GetEnabledDomainsResponse = {
	kind: 'getEnabledDomains';
	domains: string[];
};

export type SetDomainStatusRequest = {
	kind: 'setDomainStatus';
	domain: string;
	enabled: boolean;
	/** Dictates whether this should override a previous setting. */
	overrideValue: boolean;
};

export type SetDomainStatusResponse = {
	kind: 'setDomainStatus';
	/** Whether the effective enable/disable state actually changed. */
	changed: boolean;
};

export type SetDefaultDomainsStatusRequest = {
	kind: 'setDefaultDomainsStatus';
	enabled: boolean;
};

export type ResetDomainRequest = {
	kind: 'resetDomain';
	domain: string;
};

export type SetDefaultStatusRequest = {
	kind: 'setDefaultStatus';
	enabled: boolean;
};

export type AddToUserDictionaryRequest = {
	kind: 'addToUserDictionary';
	words: string[];
};

export type SetUserDictionaryRequest = {
	kind: 'setUserDictionary';
	words: string[];
};

export type GetUserDictionaryRequest = {
	kind: 'getUserDictionary';
};

export type GetUserDictionaryResponse = {
	kind: 'getUserDictionary';
	words: string[];
};

export type GetInstalledOnRequest = {
	kind: 'getInstalledOn';
};

export type GetInstalledOnResponse = {
	kind: 'getInstalledOn';
	installedOn: string | null;
};

export type GetReviewedRequest = {
	kind: 'getReviewed';
};

export type GetReviewedResponse = {
	kind: 'getReviewed';
	reviewed: boolean;
};

export type SetReviewedRequest = {
	kind: 'setReviewed';
	reviewed: boolean;
};

/**
 * Clear ignored suggestions across all websites without changing other settings: those of
 * `language`, the set language when not given, or with `allLanguages` those of every language.
 */
export type ClearIgnoredLintsRequest = {
	kind: 'clearIgnoredLints';
	allLanguages?: boolean;
	language?: string;
};

export type ClearIgnoredLintsResponse = {
	kind: 'clearIgnoredLints';
	success: boolean;
};

export type IgnoreLintRequest = {
	kind: 'ignoreLint';
	contextHash: string;
};

/** Similar to returning void. */
export type UnitResponse = {
	kind: 'unit';
};

export function createUnitResponse(): UnitResponse {
	return { kind: 'unit' };
}

export enum ActivationKey {
	Off = 'off',
	Shift = 'shift',
	Control = 'control',
}

export type GetActivationKeyRequest = {
	kind: 'getActivationKey';
};

export type GetHotkeyRequest = {
	kind: 'getHotkey';
};

export type GetActivationKeyResponse = {
	kind: 'getActivationKey';
	key: ActivationKey;
};

export type PostFormDataResponse = {
	kind: 'postFormData';
	success: boolean;
};

export type SetActivationKeyRequest = {
	kind: 'setActivationKey';
	key: ActivationKey;
};

export type OpenOptionsRequest = {
	kind: 'openOptions';
};

export type GetHotkeyResponse = {
	kind: 'getHotkey';
	hotkey: Hotkey;
};

export type SetHotkeyRequest = {
	kind: 'setHotkey';
	hotkey: Hotkey;
};

export type Modifier = 'Ctrl' | 'Shift' | 'Alt';

export type Hotkey = {
	modifiers: Modifier[];
	key: string;
};
export type OpenReportErrorRequest = {
	kind: 'openReportError';
	example: string;
	rule_id: string;
	feedback: string;
};

export type PostFormDataRequest = {
	kind: 'postFormData';
	url: string;
	formData: Record<string, string>;
};

export type SubmitSuggestionActionRequest = {
	kind: 'submitSuggestionAction';
	ruleId: string;
	action: SuggestionAction;
	context?: string;
};

export type SubmitSuggestionActionResponse = {
	kind: 'submitSuggestionAction';
	success: boolean;
};

export type SubmitSuggestionFeedbackRequest = {
	kind: 'submitSuggestionFeedback';
	ruleId: string;
	rating: number;
	comment: string;
	context?: string;
};

export type SubmitSuggestionFeedbackResponse = {
	kind: 'submitSuggestionFeedback';
	success: boolean;
};

export type WeirpackMeta = {
	id: string;
	name: string;
	filename: string;
	version: string | null;
	installedAt: string;
};

export type GetWeirpacksRequest = {
	kind: 'getWeirpacks';
};

export type GetWeirpacksResponse = {
	kind: 'getWeirpacks';
	weirpacks: WeirpackMeta[];
};

export type AddWeirpackRequest = {
	kind: 'addWeirpack';
	filename: string;
	bytes: number[];
};

export type AddWeirpackResponse = {
	kind: 'addWeirpack';
	/** Why the Weirpack was not added; `null` when it was. */
	error: string | null;
};

export type RemoveWeirpackRequest = {
	kind: 'removeWeirpack';
	id: string;
};
