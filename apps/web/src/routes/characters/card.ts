import {
	at_motet_pilot_character as character,
	type at_motet_pilot_listcharacters as list,
	type at_motet_pilot_worlddefs as defs
} from '@motet/lexicons';
import { byteLength, isString, nameTooLong } from '#lib/text.js';
import { answerIssue, trimAnswer } from '#lib/world-management/ApplicationField.svelte';
import { fieldIssue, fieldLimit } from '#lib/world-management/fields.js';

export { byteLength };

export function cardMatches(card: list.Card, author: string, key: string): boolean {
	return (
		isString(card.cid) &&
		!!card.cid &&
		card.rkey === key &&
		card.uri === `at://${author}/${character.CharacterNsid}/${key}`
	);
}

export type Sheet = character.Sheet;

export const fields = [
	{ key: 'epithet', label: 'Epithet', limit: 320 },
	{ key: 'affiliation', label: 'Affiliation', limit: 320 },
	{ key: 'homeland', label: 'From', limit: 320 },
	{ key: 'age', label: 'Age', limit: 64 },
	{ key: 'traits', label: 'Traits', limit: 640 },
	{ key: 'appearance', label: 'Appearance', limit: 4096 },
	{ key: 'motive', label: 'Motivation', limit: 4096 },
	{ key: 'relationships', label: 'Relationships', limit: 4096 }
] as const;

const fieldKeys = ['id', 'label', 'kind', 'required', 'hint', 'limit', 'multiple', 'options'];
const answerKeys = ['id', 'value'];

function onlyKeys(value: Sheet | defs.Answer | defs.Field, keys: string[]) {
	return (
		!!value &&
		Object.getPrototypeOf(value) === Object.prototype &&
		Object.keys(value).every((key) => keys.includes(key))
	);
}

function clean(value: string) {
	return isString(value) && !!value && value === trimAnswer(value);
}

function validField(field: defs.Field) {
	if (
		!onlyKeys(field, fieldKeys) ||
		!isString(field.id) ||
		!/^[a-z][a-z0-9_-]{0,35}$/.test(field.id) ||
		['name', 'summary', 'pace'].includes(field.id) ||
		!clean(field.label) ||
		(field.hint !== undefined && !clean(field.hint)) ||
		(field.required !== true && field.required !== false) ||
		(field.limit !== undefined && field.kind !== 'long')
	)
		return false;

	if (field.kind === 'choice') {
		return (
			(field.multiple === undefined || field.multiple === true || field.multiple === false) &&
			Array.isArray(field.options) &&
			field.options.length <= fieldLimit &&
			field.options.every(clean)
		);
	}

	return (
		['number', 'short', 'long'].includes(field.kind) &&
		field.options === undefined &&
		field.multiple === undefined
	);
}

function uniqueIds(entries: defs.Field[] | defs.Answer[]) {
	return new Set(entries.map(({ id }) => id)).size === entries.length;
}

function customIssue(template: defs.Field[], answers: defs.Answer[]): string {
	if (!uniqueIds(answers) || answers.some(({ id }) => !template.some((field) => id === field.id))) {
		return 'The answers don’t match this sheet.';
	}

	let bytes = 0;

	for (const field of template) {
		const value = answers.find(({ id }) => id === field.id)?.value ?? [];
		const issue = answerIssue(field, value);

		if (issue) return `“${field.label}”: ${issue}`;

		if (
			(!field.multiple && value.length > 1) ||
			(field.kind === 'choice' &&
				(new Set(value).size !== value.length ||
					value.some((option) => !field.options?.includes(option))))
		) {
			return `Check the answer for “${field.label}”.`;
		}

		for (const text of value) bytes += byteLength(text);
	}

	return bytes > 8192 ? 'Shorten the custom fields to 8,192 bytes in total.' : '';
}

// A retry sends the reviewed snapshot. Never restore values the form can't show.
export function validDraftSheet(sheet: Sheet): boolean {
	if (!sheet || Object.getPrototypeOf(sheet) !== Object.prototype) return false;

	if (sheet.fields === undefined && sheet.answers === undefined) {
		return Object.entries(sheet).every(
			([key, value]) =>
				isString(value) &&
				fields.some((field) => field.key === key && byteLength(value) <= field.limit)
		);
	}

	const { fields: template, answers } = sheet;

	return (
		onlyKeys(sheet, ['fields', 'answers']) &&
		Array.isArray(template) &&
		template.length <= fieldLimit &&
		template.every(validField) &&
		uniqueIds(template) &&
		!fieldIssue(template, true) &&
		Array.isArray(answers) &&
		answers.length <= template.length &&
		answers.every(
			(answer) =>
				onlyKeys(answer, answerKeys) &&
				Array.isArray(answer.value) &&
				answer.value.length > 0 &&
				answer.value.length <= fieldLimit &&
				answer.value.every(clean)
		) &&
		!customIssue(template, answers)
	);
}

function cleanAnswers(answers: defs.Answer[] = []): defs.Answer[] {
	return answers.flatMap(({ id, value }) => {
		const values = value.map(trimAnswer);

		return values[0] ? [{ id, value: values }] : [];
	});
}

export function publicSheet(sheet: Sheet): Sheet {
	if (sheet.fields) return { fields: sheet.fields, answers: cleanAnswers(sheet.answers) };

	const result: Sheet = {};

	for (const { key } of fields) {
		const value = sheet[key];

		if (value) result[key] = value;
	}

	return result;
}

// A blank custom template is not an edit, but must be published even with no answers.
export function filled(sheet: Sheet): boolean {
	return sheet.fields ? cleanAnswers(sheet.answers).length > 0 : changed(sheet);
}

export function changed(sheet: Sheet, previous?: Sheet): boolean {
	if (sheet.fields || previous?.fields) {
		// The repo may reorder object keys, but field, option and answer order matters.
		return (
			JSON.stringify(sheet.fields, fieldKeys) !== JSON.stringify(previous?.fields, fieldKeys) ||
			JSON.stringify(cleanAnswers(sheet.answers), answerKeys) !==
				JSON.stringify(previous?.answers, answerKeys)
		);
	}

	return fields.some(({ key }) => (sheet[key] ?? '') !== (previous?.[key] ?? ''));
}

export function checkText(name: string, summary: string, sheet: Sheet): string {
	if (!name || nameTooLong(name) || /\p{Cc}/u.test(name)) {
		return 'Enter a name of up to 64 characters (640 bytes).';
	}

	if (sheet.fields) {
		const issue = customIssue(sheet.fields, cleanAnswers(sheet.answers));

		if (issue) return issue;
	}

	for (const { key, label, limit } of fields) {
		if (byteLength(sheet[key] ?? '') > limit)
			return `Shorten “${label}” to ${limit} bytes or fewer.`;
	}

	return byteLength(summary) > 8192 ? 'Shorten the summary to 8,192 bytes or fewer.' : '';
}
