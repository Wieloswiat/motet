<script lang="ts">
	import { onMount } from 'svelte';
	import {
		at_motet_pilot_manageworld as api,
		type at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';

	let {
		world,
		actor,
		details,
		onsettled
	}: {
		world: string;
		actor: string;
		details: defs.Details;
		onsettled: (confirmed: boolean) => void;
	} = $props();

	const controller = new AbortController();
	let request: api.ManageWorldInput | undefined;
	let busy = $state(false);
	let issue = $state('');

	async function send(input: api.ManageWorldInput) {
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(35_000)]);

		const result = await procedure<api.ManageWorldInput, api.ManageWorldOutput>(
			api.ManageWorldNsid,
			input,
			signal,
			actor
		);

		signal.throwIfAborted();

		if (
			result.world !== world ||
			result.public !== true ||
			result.membersOnly !== false ||
			!result.revision ||
			!result.details
		)
			throw new Error('Unconfirmed public World');

		return result;
	}

	async function publish() {
		if (busy || controller.signal.aborted) return;
		busy = true;
		issue = '';

		try {
			const read = { actor, world, action: 'get' };

			if (!request) {
				const { revision, details: current } = await send(read);

				// Another tab may already have edited this World while finish was being retried.
				if (
					current.displayName !== details.displayName ||
					current.joinPolicy !== 'invite' ||
					current.description !== undefined ||
					current.config !== undefined
				) {
					issue = 'This World already has different settings. We left them unchanged.';

					return;
				}

				request = { actor, world, action: 'save', revision, details, op: crypto.randomUUID() };
			}

			const saved = await send(request);
			// A replay confirms the original operation, not that it is still current.
			const current = await send(read);

			if (
				current.revision !== saved.revision ||
				current.revision === request.revision ||
				current.details.displayName !== details.displayName ||
				current.details.joinPolicy !== details.joinPolicy ||
				current.details.description !== details.description ||
				!current.details.config
			) {
				issue = 'The current settings don’t match the save. Check the World in Manage.';

				return;
			}

			onsettled(true);
		} catch (error) {
			if (controller.signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired')
				issue = 'Update your permissions in Manage before saving these settings.';
			else if (code === 'Conflict') issue = 'The World changed. Check its settings in Manage.';
			else issue = 'We couldn’t confirm the settings. Keep this page open to retry.';
		} finally {
			busy = false;
		}
	}

	onMount(() => {
		void publish();

		return () => controller.abort();
	});
</script>

{#if busy}
	<p role="status">Publishing World settings. Keep this page open.</p>
{:else if issue}
	<p role="alert">{issue}</p>
	<p class="cw-note">
		Your World exists. A save may still take effect. Copy any edits you want to keep before leaving.
	</p>
	<details>
		<summary>Settings you chose</summary>
		<pre>{JSON.stringify(details, null, 2)}</pre>
	</details>
	<div class="actions">
		<button type="button" class="m-button m-button--variant_text" onclick={() => onsettled(false)}
			>Continue without confirmation</button
		>
		<button type="button" class="m-button m-button--variant_filled" onclick={publish}
			>Retry settings</button
		>
	</div>
{/if}

<style>
	summary {
		cursor: pointer;
	}
	pre {
		white-space: pre-wrap;
		font: var(--text-mono);
	}
</style>
