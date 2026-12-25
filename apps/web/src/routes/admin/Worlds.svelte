<script lang="ts">
	import { at_motet_pilot_searchworlds as directory } from '@motet/lexicons';
	import { onDestroy } from 'svelte';
	import { query } from '#lib/api.js';
	import { worldName } from '#lib/motet/world-name.js';
	import DeleteWorld from '#lib/world-management/DeleteWorld.svelte';

	let { operator }: { operator: string } = $props();
	const controller = new AbortController();
	let address = $state('');
	let found = $state.raw<{ did: string; name: string }>();
	let busy = $state(false);
	let issue = $state('');
	let notice = $state('');

	async function find(event: SubmitEvent) {
		event.preventDefault();
		const world = address.trim().replace(/^@/, '');

		if (busy || !world) return;
		busy = true;
		found = undefined;
		issue = '';
		notice = '';

		try {
			const result = await query<directory.SearchWorldsOutput>(
				(url, init) => fetch(url, { ...init, signal: controller.signal, cache: 'no-store' }),
				directory.SearchWorldsNsid,
				{ world, limit: 1 }
			);

			const [entry] = result.worlds;

			if (entry) found = { did: entry.did, name: worldName(entry) || entry.handle || entry.did };
			// The directory never lists a private World. Its DID is still enough to delete it.
			else if (world.startsWith('did:')) found = { did: world, name: world };
			else issue = 'No public World has that address. Use the DID for a private World.';
		} catch {
			if (!controller.signal.aborted) issue = 'Check the address and try again.';
		} finally {
			busy = false;
		}
	}

	onDestroy(() => controller.abort());
</script>

<form onsubmit={find}>
	<label class="m-field__root">
		<span class="m-field__label">World address or DID</span>
		<span class="m-input__root">
			<input
				class="m-input__control"
				required
				autocapitalize="none"
				spellcheck="false"
				disabled={busy}
				bind:value={address}
			/>
		</span>
	</label>
	<button class="m-button m-button--variant_tonal" type="submit" disabled={busy}>Find</button>
</form>
{#if issue}<p role="alert">{issue}</p>{/if}
{#if notice}<p role="status">{notice}</p>{/if}
{#if found}
	{@const { did, name } = found}
	<div class="world">
		<strong><bdi>{name}</bdi></strong>
		{#if name !== did}<code>{did}</code>{/if}
		{#key did}
			<DeleteWorld
				world={did}
				{name}
				actor={operator}
				ondeleted={() => {
					found = undefined;
					address = '';
					notice = `${name} deleted. Public pages may take a moment to update.`;
				}}
			/>
		{/key}
	</div>
{/if}

<style>
	form {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 12px;
	}
	label {
		flex: 1 1 280px;
	}
	p {
		margin: 0;
	}
	.world {
		display: grid;
		gap: 8px;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		overflow-wrap: anywhere;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
