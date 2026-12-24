import { worldPage } from '../world.server.js';
import type { PageServerLoad } from './$types';

export const load = worldPage satisfies PageServerLoad;
