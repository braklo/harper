// node --test src/pluginStore.test.mjs
// Reading a stored plugin copies its whole `.wasm` file, so the list of plugins must not be read
// from IndexedDB again and again.
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { test } from 'node:test';

registerHooks({
	resolve(specifier, context, next) {
		const relative = specifier.startsWith('./') && !specifier.endsWith('.ts');
		return next(relative ? `${specifier}.ts` : specifier, context);
	},
});

const records = new Map();
let reads = 0;

function request(result) {
	const req = { result };
	queueMicrotask(() => req.onsuccess?.());
	return req;
}

const store = {
	getAll: () => {
		reads++;
		return request([...records.values()]);
	},
	get: (id) => request(records.get(id)),
	put: (record) => request(records.set(record.id, record)),
	delete: (id) => request(records.delete(id)),
};
globalThis.indexedDB = {
	open: () => request({ transaction: () => ({ objectStore: () => store }), close() {} }),
};

const stored = {};
globalThis.chrome = {
	storage: {
		local: {
			get: async (key) => ({ [key]: stored[key] }),
			set: async (items) => Object.assign(stored, items),
		},
	},
	runtime: { getURL: (path) => path },
};
globalThis.fetch = async () => ({ json: async () => ({ defaultLanguage: 'en', plugins: [] }) });

const { listPlugins, removePlugin, savePlugin } = await import('./pluginStore.ts');
const ids = async () => (await listPlugins()).map((p) => p.id);

test('the list is read once until a plugin is added or removed', async () => {
	await savePlugin({ id: 'de', name: 'Deutsch', version: '0.1.0' }, new ArrayBuffer(8));
	for (let i = 0; i < 5; i++) assert.deepEqual(await ids(), ['de']);
	assert.equal(reads, 1);
	assert.equal('bytes' in (await listPlugins())[0], false);

	await savePlugin({ id: 'nl', name: 'Nederlands', version: '0.1.0' }, new ArrayBuffer(8));
	assert.deepEqual(await ids(), ['de', 'nl']);
	await removePlugin('de');
	assert.deepEqual(await ids(), ['nl']);
	assert.equal(reads, 3);
});
