// node --test src/thunderbird/language-label.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const context = {};
vm.runInNewContext(fs.readFileSync(new URL('./language-label.js', import.meta.url), 'utf8'), {
	globalThis: context,
});
const textWithCursor = (...args) => ({ ...context.harperTextWithCursor(...args) });

const text = (data) => ({ nodeType: 3, data });
const element = (nodeName, ...childNodes) => ({ nodeType: 1, nodeName, childNodes });

test('keeps the lines of a message body apart', () => {
	const second = text('This is English.');
	const body = element('BODY', text('Toto je veta.'), element('BR'), element('BR'), second);
	assert.deepEqual(textWithCursor(body, second, 4), {
		text: 'Toto je veta.\n\nThis is English.\n',
		cursor: 19,
	});
});

test('starts a new line at a block and keeps inline elements in the line', () => {
	const bold = text('tu');
	const body = element(
		'BODY',
		element('P', text('Prvý')),
		element('P', text('a '), element('B', bold), text(' druhý')),
	);
	assert.deepEqual(textWithCursor(body, bold, 2), { text: 'Prvý\na tu druhý\n', cursor: 9 });
});

test('takes a cursor between elements, and the end without a cursor', () => {
	const body = element('BODY', text('a'), element('BR'), text('b'));
	assert.equal(textWithCursor(body, body, 2).cursor, 2);
	// The body is a block, so its text ends with a new line.
	assert.equal(textWithCursor(body, null, 0).cursor, 4);
});

test('marks text no installed language covers with a question mark', () => {
	assert.equal(context.harperLabelText('sk', true), 'SK \u{1F310}');
	assert.equal(context.harperLabelText('en', false), 'EN');
	assert.equal(context.harperLabelText(null, true), '? \u{1F310}');
});
