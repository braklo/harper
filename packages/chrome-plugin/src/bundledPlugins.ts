/**
 * Language plugins packed into this build of the extension, and the language it starts with.
 *
 * Both are set when the extension is built (`HARPER_BUNDLED_PLUGINS`, `HARPER_DEFAULT_LANGUAGE`,
 * see `vite.config.ts`). The official build sets neither: no plugins and English.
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

// Replaced by `vite.config.ts` (`define`).
declare const __HARPER_BUNDLED_PLUGINS__: BundledPlugin[];
declare const __HARPER_DEFAULT_LANGUAGE__: string;

export const bundledPlugins: readonly BundledPlugin[] = __HARPER_BUNDLED_PLUGINS__;

/** The language checked until the user picks one. */
export const defaultLanguage: string = __HARPER_DEFAULT_LANGUAGE__;

export function findBundledPlugin(id: string): BundledPlugin | undefined {
	return bundledPlugins.find((p) => p.id === id);
}
