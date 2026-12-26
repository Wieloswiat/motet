import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { invalidText } from './ApplicationField.svelte';

export const fieldLimit = 12;

export function newFieldId() {
	return `q${crypto.randomUUID().replaceAll('-', '')}`;
}

export function trimFields(fields?: defs.Field[]) {
	return fields?.map((field) => ({
		...field,
		label: field.label.trim(),
		hint: field.hint?.trim() || undefined,
		options: field.options?.map((option) => option.trim())
	}));
}

export function fieldIssue(fields: defs.Field[], sheet: boolean) {
	for (const field of fields) {
		if (!field.label || invalidText(field.label, 160))
			return `Give every ${sheet ? 'field' : 'question'} a label up to 160 bytes.`;

		if (invalidText(field.hint ?? '', 320))
			return `Use up to 320 bytes of help for “${field.label}”.`;

		if (
			field.limit !== undefined &&
			(!Number.isInteger(field.limit) || field.limit < 1 || field.limit > 600)
		)
			return `Choose a word limit between 1 and 600 for “${field.label}”.`;

		if (field.kind === 'choice') {
			const options = field.options ?? [];

			if (
				options.length < 1 ||
				options.length > 12 ||
				(field.multiple && options.length < 2) ||
				new Set(options.map((v) => v.replace(/[A-Z]/g, (c) => c.toLowerCase()))).size !==
					options.length ||
				options.some((option) => !option || invalidText(option, 96))
			)
				return `Give “${field.label}” distinct options up to 96 bytes each.`;
		}
	}

	return '';
}
