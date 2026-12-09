import {
	at_motet_pilot_finishmembersworld as finish,
	at_motet_pilot_getmembersworldattempt as status,
	at_motet_pilot_reentermembersworld as reenter,
	at_motet_pilot_stagemembersworld as stage
} from '@motet/lexicons';
import { procedure, query } from '#lib/api.js';

export type AttemptStatus = status.GetMembersWorldAttemptOutput;

export function stageMembersWorld(input: stage.StageMembersWorldInput) {
	return procedure<stage.StageMembersWorldInput, stage.StageMembersWorldOutput>(
		stage.StageMembersWorldNsid,
		input
	);
}

export function membersWorldStatus(attempt: string) {
	return query<AttemptStatus>(fetch, status.GetMembersWorldAttemptNsid, { attempt });
}

export function finishMembersWorld(attempt: string) {
	return procedure<finish.FinishMembersWorldInput, finish.FinishMembersWorldOutput>(
		finish.FinishMembersWorldNsid,
		{ attempt }
	);
}

export function reenterMembersWorld(world: string) {
	return procedure<reenter.ReenterMembersWorldInput, reenter.ReenterMembersWorldOutput>(
		reenter.ReenterMembersWorldNsid,
		{ world }
	);
}
