import { readFile } from 'node:fs/promises';
import { crx } from '@crxjs/vite-plugin';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import path from 'path';
import copy from 'rollup-plugin-copy';
import sveltePreprocess from 'svelte-preprocess';
import { defineConfig, loadEnv, type Plugin, type PluginOption } from 'vite';
import type { BundledPlugin } from './src/bundledPlugins';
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

/** Writes the bundled plugins into the package. */
function bundlePlugins(plugins: PluginFile[]): Plugin {
	return {
		name: 'harper-bundle-plugins',
		apply: 'build',
		generateBundle() {
			for (const { plugin, bytes } of plugins) {
				this.emitFile({ type: 'asset', fileName: plugin.file, source: bytes });
			}
		},
	};
}

export default defineConfig(async ({ mode }) => {
	const env = loadEnv(mode, process.cwd(), '');

	const browser = env.TARGET_BROWSER ?? 'chrome';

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
			__HARPER_BUNDLED_PLUGINS__: JSON.stringify(bundled.map(({ plugin }) => plugin)),
			__HARPER_DEFAULT_LANGUAGE__: JSON.stringify(defaultLanguage),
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
			copy({
				hook: 'buildStart',
				targets: [
					{
						src: '../harper.js/dist/harper_wasm_bg.wasm',
						dest: './public/wasm',
					},
				],
			}) as unknown as PluginOption,
			bundlePlugins(bundled),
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
				'@': path.resolve(__dirname, 'src'),
			},
		},
		legacy: {
			skipWebSocketTokenCheck: true,
		},
	};
});
