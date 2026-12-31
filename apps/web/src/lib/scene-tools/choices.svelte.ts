import type { Grant, Prompt } from './api.js';

// Keep the exact choice until deselected. A refresh must never substitute a
// replacement with the same name or dice, or silently switch back to narration.
export function sceneChoices(ic: () => boolean, clearCharacter: () => void, clearRoll: () => void) {
	let npc = $state.raw<Grant>();
	let prompt = $state.raw<Prompt>();
	let removed = $state(false);

	$effect.pre(() => {
		if (!ic()) npc = undefined;
	});

	function onnpc(next?: Grant, stale = false) {
		if (next && !ic()) return;

		if (npc && stale) removed = true;

		if (next) clearCharacter();
		npc = next;
	}

	function onprompt(next?: Prompt, stale = false) {
		if (prompt && stale) removed = true;

		if (next) clearRoll();
		prompt = next;
	}

	return {
		get npc() {
			return npc;
		},
		get prompt() {
			return prompt;
		},
		get removed() {
			return removed;
		},
		onnpc,
		onprompt,
		clear(stale = false) {
			onnpc(undefined, stale);
			onprompt(undefined, stale);

			if (!stale) removed = false;
		},
		accept() {
			removed = false;
		},
		forPost() {
			return {
				...(npc && { npc }),
				...(prompt && { roll: prompt.roll, rollPrompt: prompt.prompt })
			};
		}
	};
}
