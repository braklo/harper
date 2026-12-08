// Loaded into the popup before its own code. From the compose window's popup,
// runtime.openOptionsPage() has no mail tab to open the settings in, so ask the background
// script to open them in a main window instead. A port, not a runtime message: a message would
// also reach the extension's own background script, which does not know it.
const openOptionsInMainWindow = () => {
	const port = browser.runtime.connect({ name: 'thunderbirdOpenOptions' });
	port.onMessage.addListener(() => window.close());
	port.onDisconnect.addListener(() => window.close());
};

for (const api of [globalThis.chrome?.runtime, globalThis.browser?.runtime]) {
	try {
		if (api) api.openOptionsPage = openOptionsInMainWindow;
	} catch (e) {
		console.error('[harper] could not redirect openOptionsPage', e);
	}
}
