import { at_motet_pilot_getmembersworldcreationcapability as capability } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { memberPlayStatus } from '#lib/server/member-play.js';
import type { PageServerLoad } from './$types';

type MembersCapability = 'off' | 'unavailable' | 'available';

async function membersCapability(request: Request): Promise<MembersCapability> {
	try {
		const result = await serverQuery<capability.GetMembersWorldCreationCapabilityOutput>(
			request,
			capability.GetMembersWorldCreationCapabilityNsid,
			{},
			{ timeoutMs: 2000 }
		);

		if (result.available === true) return 'available';

		if (result.available === false) return 'off';
	} catch (error) {
		// Older AppViews use this exact XRPC error for unregistered methods.
		if (
			error instanceof XrpcError &&
			error.status === 501 &&
			error.error === 'MethodNotImplemented'
		)
			return 'off';
	}

	return 'unavailable';
}

export const load: PageServerLoad = async ({ parent, request }) => {
	const signedIn = (await parent()).session !== null;

	const [creation, play] = await Promise.all([
		process.env.MOTET_WEB_MEMBERS_WORLD_CREATION === 'true' && signedIn
			? membersCapability(request)
			: ('off' as const),
		memberPlayStatus(request, signedIn)
	]);

	return {
		worldHandleDomain:
			process.env.MOTET_WORLD_HANDLE_DOMAIN?.trim().toLowerCase().replace(/^\./, '') || null,
		membersCapability: creation,
		memberPlay: play.kind
	};
};
