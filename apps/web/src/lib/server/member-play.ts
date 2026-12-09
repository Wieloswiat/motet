import {
	decodeMemberSceneStatus,
	memberSceneStatusMethod,
	type MemberSceneStatus
} from '#lib/member-play/api.js';
import { serverQuery } from './appview.js';

export async function memberPlayStatus(
	request: Request,
	signedIn: boolean
): Promise<MemberSceneStatus | null> {
	if (process.env.MOTET_WEB_MEMBERS_PLAY !== 'true' || !signedIn) return null;

	try {
		// This controlled method only reports an opaque choice; it never reads the Scene.
		const result = await serverQuery<MemberSceneStatus>(
			request,
			memberSceneStatusMethod,
			{},
			{ timeoutMs: 2000 }
		);

		return decodeMemberSceneStatus(result);
	} catch {
		return null;
	}
}
