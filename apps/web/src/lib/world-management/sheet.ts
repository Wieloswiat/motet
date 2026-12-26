import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { fieldIssue } from './fields.js';

// Name always carries over. An explicit empty list also turns off the pitch default.
export function sheetMappings(config?: defs.Config): defs.Mapping[] {
	if (config?.sheetMappings) return config.sheetMappings;
	const pitch = config?.recruiting?.fields?.find(({ id }) => id === 'pitch');

	return pitch && pitch.kind !== 'choice' ? [{ question: 'pitch', target: 'summary' }] : [];
}

// Offer only destinations that can hold every valid answer, not just the first choice.
export function fits(question: defs.Field, field: defs.Field): boolean {
	switch (field.kind) {
		case 'number':
			return question.kind === 'number';
		case 'short':
			return question.kind === 'short' || question.kind === 'number';
		case 'long': {
			if (question.kind === 'number') return true;

			if (question.kind === 'choice') return false;

			if (field.limit === undefined) return true;
			// A single line fits at most 128 one-byte words in 256 bytes.
			const limit = question.kind === 'short' ? 128 : question.limit;

			return limit !== undefined && limit <= field.limit;
		}

		case 'choice':
			return (
				question.kind === 'choice' &&
				(!question.multiple || !!field.multiple) &&
				!!question.options?.every((option) => field.options?.includes(option))
			);
		default:
			return false;
	}
}

export function sheetIssue(config: defs.Config) {
	const fields = config.sheetFields ?? [];
	const issue = fieldIssue(fields, true);

	if (issue) return `Character sheet: ${issue}`;

	for (const { question, target } of config.sheetMappings ?? []) {
		const source = config.recruiting?.fields?.find(({ id }) => id === question);
		const field = fields.find(({ id }) => id === target);

		if (
			!source ||
			(target === 'summary' ? source.kind === 'choice' : !field || !fits(source, field))
		)
			return `Character sheet: choose a different destination for “${source?.label ?? question}” or stop copying it.`;
	}

	return '';
}
