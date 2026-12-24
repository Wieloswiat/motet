import { characters } from '#lib/demo/screens/characters.js';
import type { PageLoad } from './$types';

export const load: PageLoad = () => ({ screen: characters });
