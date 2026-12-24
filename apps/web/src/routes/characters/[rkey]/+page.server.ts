import { error, redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { at_motet_pilot_getcharacter as get } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { characterContext } from '../context.js';
import { cardMatches } from '../card.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent, url }) => {
	const { session, sessionUnavailable } = await parent();

	if (sessionUnavailable) error(503, 'Could not check your account.');

	if (!session) redirect(303, resolve('/characters'));
	const author = url.searchParams.get('author');

	if (author && author !== session.did) error(403, 'Switch to the player who owns this card.');
	const context = characterContext(url.searchParams.get('world'), url.searchParams.get('scene'));

	try {
		const card = await serverQuery<get.GetCharacterOutput>(request, get.GetCharacterNsid, {
			rkey: params.rkey
		});

		if (!cardMatches(card, session.did, params.rkey)) throw new Error('Unexpected character');

		return { card, player: session, context };
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 404 || cause.status === 400)) {
			error(404, 'Character not found in your account.');
		}

		error(502, 'Could not load this character.');
	}
};
