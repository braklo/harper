// node --test src/thunderbird/subject.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const context = {};
vm.runInNewContext(fs.readFileSync(new URL('./subject.js', import.meta.url), 'utf8'), {
	globalThis: context,
});
const { applySuggestion } = context.harperSubject;
// Arrays made in the other context have another prototype, which deepEqual tells apart.
const subjectFindings = (groups) =>
	JSON.parse(JSON.stringify(context.harperSubject.subjectFindings(groups)));

test('applies each kind of suggestion to the span', () => {
	const span = { start: 6, end: 13 };
	assert.equal(
		applySuggestion('Ahoj, stastni ľudia', span, { kind: 0, replacement_text: 'šťastní' }),
		'Ahoj, šťastní ľudia',
	);
	assert.equal(
		applySuggestion('Toto je  veta', { start: 7, end: 9 }, { kind: 0, replacement_text: ' ' }),
		'Toto je veta',
	);
	assert.equal(applySuggestion('a  b', { start: 1, end: 2 }, { kind: 1 }), 'a b');
	assert.equal(
		applySuggestion('Ahoj Peter', { start: 0, end: 4 }, { kind: 2, replacement_text: ',' }),
		'Ahoj, Peter',
	);
	assert.equal(applySuggestion('abc', { start: 0, end: 1 }, { kind: 9 }), 'abc');
});

test('lists the findings of all sources in the order of the subject', () => {
	const lint = (start, end, problem, suggestions) => ({
		span: { start, end },
		problem_text: problem,
		message_html: `<b>${problem}</b>`,
		suggestions,
	});
	const findings = subjectFindings({
		Spelling: [lint(10, 17, 'stastni', [{ kind: 0, replacement_text: 'šťastní' }])],
		Comma: [
			lint(0, 4, 'Ahoj', [{ kind: 2, replacement_text: ',' }]),
			lint(20, 21, 'x', [{ kind: 1 }]),
		],
	});
	assert.deepEqual(
		findings.map((f) => [f.span.start, f.problem, f.suggestions.map((s) => s.label)]),
		[
			[0, 'Ahoj', ['Ahoj,']],
			[10, 'stastni', ['šťastní']],
			[20, 'x', ['Remove “x”']],
		],
	);
	assert.deepEqual(subjectFindings(undefined), []);
});

test('leaves out text in a language that is not installed', () => {
	const span = { start: 0, end: 7 };
	const findings = subjectFindings({
		'Unknown language': [
			{
				span: { start: 8, end: 30 },
				problem_text: 'x',
				message_html: '',
				suggestions: [],
				unknown_language: {},
			},
		],
		Spelling: [{ span, problem_text: 'stastni', message_html: '', suggestions: [] }],
	});
	assert.deepEqual(
		findings.map((f) => f.problem),
		['stastni'],
	);
});

test('says when the subject is not checked, and names its language', () => {
	const { subjectUnchecked, subjectLanguage } = context.harperSubject;
	assert.equal(subjectUnchecked({ Language: [{ unknown_language: {} }] }), true);
	assert.equal(subjectUnchecked({ Spelling: [{}] }), false);
	assert.equal(subjectUnchecked(undefined), false);
	const installed = [{ id: 'sk' }];
	assert.equal(subjectLanguage({ auto: true, installed, missing: null }, 'sk'), 'SK \u{1F310}');
	assert.equal(subjectLanguage({ auto: false, installed, missing: null }, 'en'), 'EN');
	assert.equal(subjectLanguage({ auto: true, installed: [], missing: null }, 'en'), '');
	assert.equal(subjectLanguage({ auto: true, installed, missing: null }, null), '? \u{1F310}');
});
