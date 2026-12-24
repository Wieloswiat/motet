import { listWorlds } from './worlds.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent, request }) => {
	const { session } = await parent();

	const [yours, discover] = await Promise.all([
		session && listWorlds(request, { mine: true }, 4),
		listWorlds(request, {}, 8)
	]);

	return {
		yours: yours === 'invalid' ? null : yours,
		discover: discover === 'invalid' ? null : discover
	};
};
