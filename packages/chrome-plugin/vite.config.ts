import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { crx } from '@crxjs/vite-plugin';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import path from 'path';
import copy from 'rollup-plugin-copy';
import sveltePreprocess from 'svelte-preprocess';
import { type ConfigEnv, loadEnv, type Plugin, type PluginOption, type UserConfig } from 'vite';
import analytics from './analytics.json' with { type: 'json' };
import type { BundledPlugin, BundleIndex } from './src/bundledPlugins';
import manifest from './src/manifest';

type PluginFile = { plugin: BundledPlugin; bytes: Buffer };

/**
 * Language plugins to pack into the extension (`HARPER_BUNDLED_PLUGINS`: paths of
 * `harper-<language>.wasm` files, separated like `PATH`). Each is loaded once here, which checks
 * that it is a plugin this Harper can run and gives its id, name and version.
 */
async function readBundledPlugins(list: string | undefined): Promise<PluginFile[]> {
	const paths = (list ?? '').split(path.delimiter).filter((p) => p.trim() !== '');
	if (paths.length === 0) return [];

	const { PluginLinter } = await import('harper.js');
	const plugins: PluginFile[] = [];
	for (const file of paths) {
		const bytes = await readFile(file);
		const linter = new PluginLinter({ plugin: new Uint8Array(bytes) });
		const info = await linter.info();
		await linter.dispose();
		if (plugins.some((p) => p.plugin.id === info.id)) {
			throw new Error(`HARPER_BUNDLED_PLUGINS: two plugins for '${info.id}'`);
		}
		plugins.push({
			plugin: {
				id: info.id,
				name: info.name,
				version: info.plugin_version,
				size: bytes.byteLength,
				file: `plugins/harper-${info.id}.wasm`,
			},
			bytes,
		});
	}
	return plugins;
}

/** Writes the bundled plugins and `plugins/index.json`, which lists them, into the package. */
function bundlePlugins(plugins: PluginFile[], defaultLanguage: string): Plugin {
	return {
		name: 'harper-bundle-plugins',
		apply: 'build',
		generateBundle() {
			for (const { plugin, bytes } of plugins) {
				this.emitFile({ type: 'asset', fileName: plugin.file, source: bytes });
			}
			const index: BundleIndex = { defaultLanguage, plugins: plugins.map((p) => p.plugin) };
			this.emitFile({
				type: 'asset',
				fileName: 'plugins/index.json',
				source: `${JSON.stringify(index, null, '\t')}\n`,
			});
		},
	};
}

/** Identify the source checkout. This does not include uncommitted changes. */
function readBuildCommit(): string {
	return execFileSync('git', ['rev-parse', '--verify', 'HEAD'], {
		cwd: import.meta.dirname,
		encoding: 'utf8',
	}).trim();
}

/** Reject missing or unexpected settings rather than silently changing what a build collects. */
export function parseAnalyticsConfig(value: unknown) {
	if (
		typeof value !== 'object' ||
		value === null ||
		Object.keys(value).length !== 3 ||
		!('starRatingOdds' in value) ||
		typeof value.starRatingOdds !== 'number' ||
		!Number.isFinite(value.starRatingOdds) ||
		value.starRatingOdds < 0 ||
		value.starRatingOdds > 1 ||
		!('suggestionActionsEnabled' in value) ||
		typeof value.suggestionActionsEnabled !== 'boolean' ||
		!('includeContext' in value) ||
		typeof value.includeContext !== 'boolean'
	) {
		throw new Error(
			'analytics.json must contain only starRatingOdds (0 to 1) and boolean flags suggestionActionsEnabled and includeContext.',
		);
	}
	return {
		starRatingOdds: value.starRatingOdds,
		suggestionActionsEnabled: value.suggestionActionsEnabled,
		includeContext: value.includeContext,
	};
}

/** Browser test builds share the primary build's WASM file and override the analytics settings. */
export default async function config(
	{ mode }: Pick<ConfigEnv, 'mode'>,
	fixture?: {
		browser: string;
		starRatingOdds: number;
		suggestionActionsEnabled?: boolean;
		includeContext?: boolean;
	},
): Promise<UserConfig> {
	const env: Record<string, string> = fixture ? {} : loadEnv(mode, process.cwd(), '');
	const browser = fixture?.browser ?? env.TARGET_BROWSER ?? 'chrome';
	const settings = fixture
		? {
				starRatingOdds: fixture.starRatingOdds,
				suggestionActionsEnabled: fixture.suggestionActionsEnabled ?? false,
				includeContext: fixture.includeContext ?? false,
			}
		: parseAnalyticsConfig(analytics);
	if (browser !== 'chrome' && browser !== 'firefox') {
		throw new Error('UNSUPPORTED BROWSER TYPE');
	}

	console.log(`Building for ${browser}`);

	const production = mode === 'production';

	const bundled = await readBundledPlugins(env.HARPER_BUNDLED_PLUGINS);
	const defaultLanguage = env.HARPER_DEFAULT_LANGUAGE?.trim() || 'en';
	for (const { plugin } of bundled) {
		console.log(`Bundling the language plugin ${plugin.id} ${plugin.version}`);
	}
	if (defaultLanguage !== 'en' && !bundled.some(({ plugin }) => plugin.id === defaultLanguage)) {
		console.warn(
			`HARPER_DEFAULT_LANGUAGE is '${defaultLanguage}', but no bundled plugin has that id; ` +
				'the extension starts in English until the plugin is added.',
		);
	}

	return {
		define: {
			__SUGGESTION_FEEDBACK__: JSON.stringify(
				settings.starRatingOdds > 0 || settings.suggestionActionsEnabled
					? { ...settings, commit: readBuildCommit() }
					: null,
			),
		},
		build: {
			minify: false,
			outDir: 'build',
			rollupOptions: {
				output: {
					chunkFileNames: 'assets/chunk-[hash].js',
				},
			},
		},
		plugins: [
			!fixture &&
				(copy({
					hook: 'buildStart',
					targets: [
						{
							src: '../harper.js/dist/harper_wasm_bg.wasm',
							dest: './public/wasm',
						},
					],
				}) as unknown as PluginOption),
			bundlePlugins(bundled, defaultLanguage),
			tailwindcss(),
			crx({ manifest, browser }) as unknown as PluginOption,
			svelte({
				compilerOptions: {
					dev: !production,
				},
				preprocess: sveltePreprocess(),
			}),
		],
		resolve: {
			alias: {
				'@': path.resolve(import.meta.dirname, 'src'),
			},
		},
		legacy: {
			skipWebSocketTokenCheck: true,
		},
	};
}
