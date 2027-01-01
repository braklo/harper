/**
 * Language plugins packed into this package of the extension, and the language it starts with.
 *
 * Both are read from `plugins/index.json` in the package, so a plugin can be added to a built
 * package by copying the `.wasm` file in and rewriting that file. The build writes it from
 * `HARPER_BUNDLED_PLUGINS` and `HARPER_DEFAULT_LANGUAGE` (see `vite.config.ts`); the official
 * build sets neither: no plugins and English.
 */

export type BundledPlugin = {
	id: string;
	name: string;
	version: string;
	/** Size in bytes. */
	size: number;
	/** The plugin's path inside the package. */
	file: string;
};

export type BundleIndex = {
	/** The language checked until the user picks one. */
	defaultLanguage: string;
	plugins: BundledPlugin[];
};

export const BUNDLE_INDEX_FILE = 'plugins/index.json';

let index: Promise<BundleIndex> | undefined;

/** The package's index, read once. A package without a readable one has no plugins. */
export function readBundleIndex(): Promise<BundleIndex> {
	index ??= fetch(chrome.runtime.getURL(BUNDLE_INDEX_FILE))
		.then((response) => response.json())
		.then((data: BundleIndex) => {
			if (typeof data.defaultLanguage !== 'string' || !Array.isArray(data.plugins)) {
				throw new Error('unexpected content');
			}
			return data;
		})
		.catch((err) => {
			console.warn(`Harper: cannot read ${BUNDLE_INDEX_FILE}:`, err);
			return { defaultLanguage: 'en', plugins: [] };
		});
	return index;
}

export async function findBundledPlugin(id: string): Promise<BundledPlugin | undefined> {
	return (await readBundleIndex()).plugins.find((p) => p.id === id);
}
