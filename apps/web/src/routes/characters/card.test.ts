import { expect, it } from 'vitest';
import { changed, checkText, filled, publicSheet, validDraftSheet } from './card.js';

const origin = { id: 'origin', label: 'From', kind: 'short', required: false };

const ship = {
	id: 'ship',
	label: 'Ship',
	kind: 'choice',
	options: ['Kite', 'Tern'],
	required: true
};

// Treating a blank template like a missing sheet would restore all the classic fields on publish.
it('an untouched custom sheet survives publication without blocking navigation', () => {
	for (const fields of [[], [origin]]) {
		const draft = { fields, answers: [] };
		expect(filled(draft)).toBe(false);
		expect(changed(draft)).toBe(true);
		expect(publicSheet(draft)).toEqual(draft);
		expect(validDraftSheet(draft)).toBe(true);
	}
});

// Unknown answers, duplicate IDs and extra keys could carry content the author never sees on retry.
it('restores a pending sheet only when every stored answer can be reviewed', () => {
	const answer = { id: 'ship', value: ['Tern'] };
	const draft = { fields: [ship, origin], answers: [answer] };
	expect(validDraftSheet(draft)).toBe(true);

	for (const invalid of [
		{ fields: draft.fields },
		{ answers: draft.answers },
		{ ...draft, traits: 'Private' },
		{ ...draft, fields: [ship, ship] },
		{ ...draft, fields: [ship, { ...origin, id: 'pace' }] },
		{ ...draft, fields: [{ ...ship, notes: 'Private' }] },
		{ ...draft, answers: [] },
		{ ...draft, answers: [answer, answer] },
		{ ...draft, answers: [{ ...answer, notes: 'Private' }] },
		{ ...draft, answers: [answer, { id: 'unknown', value: ['Private'] }] },
		{ ...draft, answers: [{ ...answer, value: ['Tern', 'Kite'] }] },
		{ ...draft, answers: [{ ...answer, value: ['Unknown'] }] },
		{ ...draft, answers: [answer, { id: 'origin', value: ['\uFEFF'.repeat(86)] }] }
	]) {
		expect(validDraftSheet(invalid)).toBe(false);
	}
});

// Counting UTF-16 units or ignoring a second selected option lets oversized sheets reach the host.
it('limits answers together in UTF-8 bytes, independently of the summary', () => {
	const prose = { label: 'Story', kind: 'long', required: true };

	const fields = [
		{ ...prose, id: 'start' },
		{ ...prose, id: 'end' },
		{ ...ship, multiple: true }
	];

	const answers = [
		{ id: 'start', value: ['海'.repeat(1365)] },
		{ id: 'end', value: ['x'.repeat(4089)] },
		{ id: 'ship', value: ['Tern', 'Kite'] }
	];

	const draft = { fields, answers };
	expect(checkText('Robin', 'x'.repeat(8192), draft)).toBe('');
	expect(validDraftSheet(draft)).toBe(true);
	answers[0].value[0] += 'x';
	expect(checkText('Robin', '', draft)).toMatch(/8,192/);
	expect(validDraftSheet(draft)).toBe(false);
});
