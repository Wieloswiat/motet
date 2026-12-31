import { worldPage } from '../world.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = (event) => {
	event.setHeaders({ 'referrer-policy': 'no-referrer' });

	return worldPage(event);
};
