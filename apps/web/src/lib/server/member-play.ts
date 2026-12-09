import { XrpcError } from '#lib/api.js';
import { decodeMemberSceneStatus, type MemberSceneStatus } from '#lib/member-play/api.js';
import { serverMemberSceneStatus } from './appview.js';

export type MemberPlayStatus =
	{ kind: 'off' | 'unavailable' } | { kind: 'available'; status: MemberSceneStatus };

export async function memberPlayStatus(
	request: Request,
	signedIn: boolean
): Promise<MemberPlayStatus> {
	if (process.env.MOTET_WEB_MEMBERS_PLAY !== 'true' || !signedIn) return { kind: 'off' };

	try {
		const result = await serverMemberSceneStatus(request);

		if (result === undefined) return { kind: 'off' };

		const status = decodeMemberSceneStatus(result);

		return status ? { kind: 'available', status } : { kind: 'unavailable' };
	} catch (error) {
		if (
			error instanceof XrpcError &&
			error.status === 501 &&
			(error.error === 'MethodNotImplemented' || error.error === 'NotSupported')
		)
			return { kind: 'off' };

		return { kind: 'unavailable' };
	}
}
