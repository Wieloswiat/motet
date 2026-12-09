import { at_motet_pilot_getmembersworldcreationcapability as capability } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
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

export const load: PageServerLoad = async ({ parent, request }) => ({
	worldHandleDomain: process.env.MOTET_WORLD_HANDLE_DOMAIN?.trim() || null,
	membersCapability:
		process.env.MOTET_WEB_MEMBERS_WORLD_CREATION === 'true' && (await parent()).session !== null
			? await membersCapability(request)
			: 'off'
});
