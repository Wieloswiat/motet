import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { readPlaces, type Place } from './reading.js';
import type { SceneView } from './records.js';

export function savedScenes(world: string, actor?: string) {
	const saved = new Map<string, Place>();

	if (actor) {
		for (const mark of readPlaces(actor)) {
			if (mark.world === world) saved.set(mark.scene, mark);
		}
	}

	return saved;
}

export function sceneFilters(actor: string | undefined, saved: ReadonlyMap<string, Place>) {
	const filters = [
		{ id: 'all', label: 'All scenes', icon: 'forum', matches: () => true },
		{
			id: 'closed',
			label: 'Closed',
			icon: 'archive',
			matches: (scene: SceneView) => scene.state === 'closed'
		}
	];

	if (actor) {
		filters.splice(
			1,
			0,
			{
				id: 'yours',
				label: 'Yours',
				icon: 'person',
				matches: (scene: SceneView) => scene.cast.includes(actor)
			},
			{
				id: 'saved',
				label: 'Saved',
				icon: 'bookmark',
				matches: (scene: SceneView) => saved.has(scene.key)
			}
		);
	}

	return filters;
}

export function groupScenes(scenes: SceneView[], locations: defs.Place[]) {
	const ids = new Set(locations.map(({ id }) => id));

	// Scene and settings projections can arrive in either order. Never lose unplaced scenes.
	const groups = Map.groupBy(scenes, ({ location }) =>
		location && ids.has(location) ? location : undefined
	);

	const sections: { location?: defs.Place; rows: SceneView[] }[] = [];

	for (const location of locations) {
		const rows = groups.get(location.id);

		if (rows) sections.push({ location, rows });
	}

	const other = groups.get(undefined);

	if (other) sections.push({ rows: other });

	return sections;
}
