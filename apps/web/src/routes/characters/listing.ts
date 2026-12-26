import {
	at_motet_pilot_managecharacter as listing,
	at_motet_pilot_manageworld as management,
	at_motet_pilot_membership as membership
} from '@motet/lexicons';
import { procedure, XrpcError } from '#lib/api.js';
import { isString } from '#lib/text.js';

// A public World page can outlive a conversion, removal or archive. Check the
// active account before publishing a new public card specifically for it.
export async function publicMember(actor: string, world: string, signal: AbortSignal) {
	const { status, membersOnly, archived } = await procedure<
		membership.MembershipInput,
		membership.MembershipOutput
	>(membership.MembershipNsid, { actor, world, action: 'status' }, signal, actor);

	if (archived) return 'archived';

	if (membersOnly) return 'private';

	if (membersOnly === false && (status === 'member' || status === 'owner')) return status;

	return 'outside';
}

// An owner may withdraw a listing after archiving. Read only on request:
// membership status would bring back the owner's entire roster.
export async function publicWorldOwner(actor: string, world: string, signal: AbortSignal) {
	const settings = await procedure<management.ManageWorldInput, management.ManageWorldOutput>(
		management.ManageWorldNsid,
		{ actor, world, action: 'get' },
		signal,
		actor
	);

	return settings.world === world && settings.public === true && settings.membersOnly === false;
}

export async function changeListing(input: listing.ManageCharacterInput, signal: AbortSignal) {
	const result = await procedure<listing.ManageCharacterInput, listing.ManageCharacterOutput>(
		listing.ManageCharacterNsid,
		input,
		signal,
		input.actor
	);

	if (
		result.author !== input.author ||
		result.world !== input.world ||
		result.rkey !== input.rkey ||
		(input.action === 'add'
			? !isString(result.listingCid) || !result.listingCid
			: result.listingCid !== undefined)
	)
		throw new Error('Unconfirmed character listing');
}

export function listingIssue(cause: unknown, remove = false) {
	if (cause instanceof XrpcError) {
		if (cause.error === 'OAuthSessionRequired')
			return 'Update your permissions to change the listing.';

		if (cause.status === 404)
			return 'Card or World unavailable. Check your cards and the directory.';

		if (cause.status === 409)
			return 'The listing changed. Check the World directory before trying again.';

		if (cause.status === 403)
			return remove
				? 'Only the card author or World owner can remove a listing.'
				: 'Check your membership and whether the World is still open.';
	}

	return 'Couldn’t confirm the listing. Check the World directory or retry.';
}
