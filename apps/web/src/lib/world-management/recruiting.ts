import type {
	at_motet_pilot_worlddefs as defs,
	at_motet_pilot_querydefs as query
} from '@motet/lexicons';

// Keep the owner's order. Only a leading pace question belongs with the rules;
// Story starts at the first long answer after the character's name.
export function applicationSteps(fields: defs.Field[]) {
	const character = fields[0]?.id === 'pace' ? 1 : 0;
	const name = fields.findIndex((field) => field.id === 'name');
	const story = fields.findIndex((field, i) => i > name && field.kind === 'long');
	const steps = [{ title: 'Before you start', fields: fields.slice(0, character) }];

	if (fields.length > character) {
		steps.push({
			title: 'Character',
			fields: fields.slice(character, story < 0 ? undefined : story)
		});
	}

	if (story >= 0) steps.push({ title: 'Story', fields: fields.slice(story) });

	return steps;
}

// Owners can retain the announcement when they switch to invitations.
export function worldPitch(world: query.World) {
	const description = world.description?.trim();

	if (
		world.config?.archived ||
		description ||
		(world.joinPolicy !== 'open' && world.joinPolicy !== 'approval')
	)
		return description;
	const call = world.config?.recruiting;

	if (!call || call.seats === 0 || (call.closesAt && Date.parse(call.closesAt) <= Date.now()))
		return;

	return call.notice?.trim();
}
