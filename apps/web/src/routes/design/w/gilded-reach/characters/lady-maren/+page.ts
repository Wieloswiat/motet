import { characterSheet } from '#lib/demo/screens/character-sheet.js';
import type { PageLoad } from './$types';

export const load: PageLoad = () => ({ screen: characterSheet });
