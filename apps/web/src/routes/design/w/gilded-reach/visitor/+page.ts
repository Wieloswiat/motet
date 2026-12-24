import { worldVisitor } from '#lib/demo/screens/world-visitor.js';
import type { PageLoad } from './$types';

export const load: PageLoad = () => ({ screen: worldVisitor });
