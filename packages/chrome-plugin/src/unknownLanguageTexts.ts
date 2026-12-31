import { findBundledPlugin } from './bundledPlugins';

/**
 * What is said about text in a language that is not installed, kept apart from the code so that it
 * can move to a shared translation system. `body` is the same sentence pair in `harper-ls`.
 */
const EN = {
	'unknownLanguage.title': 'Language not installed',
	'unknownLanguage.body':
		"This text doesn't look like English or any other installed language, so Harper isn't checking it. To check it, add a language plugin.",
	'unknownLanguage.list': 'List of languages',
	'unknownLanguage.settings': 'Go to Harper settings',
};

const SK: typeof EN = {
	'unknownLanguage.title': 'Jazyk nie je nainštalovaný',
	'unknownLanguage.body':
		'Tento text nevyzerá ako angličtina ani iný nainštalovaný jazyk, preto ho Harper nekontroluje. Ak ho chcete kontrolovať, pridajte jazykový modul.',
	'unknownLanguage.list': 'Zoznam jazykov',
	'unknownLanguage.settings': 'Otvoriť nastavenia Harpera',
};

/** Until the list of language plugins has its own address. */
export const LANGUAGE_LIST_URL =
	'https://writewithharper.com/docs/integrations/available-languages';

/** Slovak in a package that comes with the Slovak plugin, English in any other. */
export async function unknownLanguageTexts(): Promise<typeof EN> {
	return (await findBundledPlugin('sk')) ? SK : EN;
}
