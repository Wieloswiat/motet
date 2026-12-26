import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { byteLength } from '#lib/text.js';
import { invalidText } from './ApplicationField.svelte';

export const placeLimit = 48;

function trimmed(place: defs.Place): defs.Place {
	return {
		...place,
		name: place.name.trim(),
		description: place.description?.trim() || undefined
	};
}

export function buildPlaces({ locations, arcs, announcement }: defs.Config) {
	return {
		locations: locations?.map(trimmed),
		arcs: arcs?.map(trimmed),
		announcement: announcement && {
			title: announcement.title.trim(),
			body: announcement.body.trim()
		}
	};
}

export function placesIssue(config: defs.Config) {
	for (const kind of ['locations', 'arcs'] as const) {
		const label = kind === 'locations' ? 'Locations' : 'Story arcs';
		const places = config[kind] ?? [];

		if (places.length > placeLimit)
			return `${label}: keep up to ${placeLimit}, including archived entries.`;

		for (const [index, place] of places.entries()) {
			if (!place.name || invalidText(place.name, 160))
				return `${label}: enter a name of up to 160 bytes for item ${index + 1}.`;

			if (invalidText(place.description ?? '', 480, true))
				return `${label}: use up to 480 bytes for the description of “${place.name}”.`;
		}
	}

	const notice = config.announcement;

	if (notice && (!notice.title || invalidText(notice.title, 240)))
		return 'Enter an announcement title of up to 240 bytes.';

	if (notice && (!notice.body || invalidText(notice.body, 3000, true)))
		return 'Enter an announcement of up to 3,000 bytes.';

	// The World reserves room for the profile reference and the public record’s JSON formatting.
	const budget = config.sheetFields || config.sheetMappings ? 93 : 94;

	if (byteLength(JSON.stringify(config)) > budget * 1024)
		return 'These World settings are too long to save together. Shorten some descriptions or rules.';

	return '';
}
