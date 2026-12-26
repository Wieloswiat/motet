<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import type { at_motet_pilot_listworldcharacters as directory } from '@motet/lexicons';
	import { XrpcError } from '#lib/api.js';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import PublicCardPicker from '#lib/components/PublicCardPicker.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { changeListing, listingIssue, publicWorldOwner } from '../../../characters/listing.js';
	import { ownerSheet } from '../../../characters/context.js';

	// A World owner can remove a blocked player's listing without seeing the name.
	type Choice = { rkey: string; name?: string };

	type Listing = Pick<directory.Entry, 'author' | 'listingCid'> & { card: Choice };

	let { actor, world, entry }: { actor: string; world: string; entry?: Listing } = $props();
	let chosen = $state.raw<Choice>();
	let active = $state(false);
	let owner = $state(false);
	const permitted = $derived(!entry || actor === entry.author || owner);
	let done = $state(false);
	let busy = $state(false);
	let issue = $state('');
	let renew = $state(false);
	let operation = '';
	const requests = new AbortController();
	const remove = $derived(!!entry);

	function signal() {
		return AbortSignal.any([requests.signal, AbortSignal.timeout(35_000)]);
	}

	onMount(() => {
		active = true;

		return onAccountLeave(() => {
			requests.abort();
			active = false;
			owner = false;
			chosen = undefined;
		});
	});

	async function checkOwner() {
		if (!active || busy || permitted) return;
		busy = true;
		issue = '';
		renew = false;

		try {
			const request = signal();
			const confirmed = await publicWorldOwner(actor, world, request);
			request.throwIfAborted();
			owner = confirmed;
		} catch (cause) {
			renew = cause instanceof XrpcError && cause.error === 'OAuthSessionRequired';
		} finally {
			busy = false;
		}

		if (!owner) issue = 'Couldn’t confirm World ownership.';
	}

	function choose(card?: Choice) {
		chosen = card;
		issue = '';
		renew = false;
		operation = card ? crypto.randomUUID() : '';
	}

	async function confirm() {
		if (!active || busy || !chosen || !permitted || done || (entry && !entry.listingCid)) return;
		busy = true;
		issue = '';
		renew = false;

		try {
			await changeListing(
				{
					actor,
					world,
					author: entry?.author ?? actor,
					rkey: chosen.rkey,
					op: operation,
					action: remove ? 'remove' : 'add',
					swapRecord: entry?.listingCid
				},
				signal()
			);

			if (requests.signal.aborted) return;
			done = true;
		} catch (cause) {
			issue = listingIssue(cause, remove);
			renew = cause instanceof XrpcError && cause.error === 'OAuthSessionRequired';
		} finally {
			busy = false;
		}

		if (done && !remove) await invalidateAll();
	}
</script>

{#snippet errors()}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if renew}<RenewSession {actor} disabled={busy} />{/if}
{/snippet}

{#if active}
	{#if !permitted}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			disabled={busy}
			onclick={checkOwner}>{busy ? 'Checking…' : 'World owner controls'}</button
		>
		{@render errors()}
	{:else if done}
		<p role="status">
			{remove ? 'Listing removed.' : 'Character added.'} The directory may take a moment to update.
			<a
				data-sveltekit-reload
				href={resolve('/w/[world]/characters', { world: encodeURIComponent(world) })}
				>View directory</a
			>
		</p>
	{:else if chosen}
		<div class="confirm">
			{#if remove}
				<p>
					Remove <bdi>{chosen.name ?? 'this hidden character'}</bdi> from the directory? This won’t delete
					the card. Characters with public posts still appear here.
				</p>
			{:else}
				<p>
					List <a href={ownerSheet(actor, chosen.rkey, { world })}><bdi>{chosen.name}</bdi></a> here?
					Anyone can see the link to this World. The card keeps its existing fields.
				</p>
			{/if}
			{@render errors()}
			<button
				class="m-button m-button--variant_filled m-button--size_sm"
				type="button"
				disabled={busy}
				onclick={confirm}>{remove ? 'Confirm removal' : 'Add to World'}</button
			>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				disabled={busy}
				onclick={() => choose()}>Cancel</button
			>
		</div>
	{:else if entry}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			onclick={() => choose(entry.card)}>Remove listing</button
		>
	{:else}
		<PublicCardPicker {actor} label="Add existing character" {choose} renewHere />
	{/if}
{/if}

<style>
	.confirm {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
		padding: 16px;
		background: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
	}
	p {
		flex-basis: 100%;
		margin: 0;
		overflow-wrap: anywhere;
	}
</style>
