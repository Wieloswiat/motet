import { error, redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { at_motet_pilot_getcharacter as get } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from '../card.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent }) => {
	const { session, sessionUnavailable } = await parent();

	if (sessionUnavailable) error(503, 'Could not check your account.');

	if (!session) redirect(303, resolve('/characters'));

	try {
		const card = await serverQuery<get.GetCharacterOutput>(request, get.GetCharacterNsid, {
			rkey: params.rkey
		});

		if (!cardMatches(card, session.did, params.rkey)) throw new Error('Unexpected character');

		return { card, player: session };
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 404 || cause.status === 400)) {
			error(404, 'Character not found in your account.');
		}

		error(502, 'Could not load this character.');
	}
};
