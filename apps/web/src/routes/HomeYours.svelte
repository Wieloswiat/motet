<script lang="ts">
	import { onMount } from 'svelte';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import type { HostedWorld } from '#lib/member-play/api.js';
	import { preferences } from '#lib/inbox/client.js';
	import { resource } from '#lib/inbox/resource.svelte.js';
	import { lastWorld } from '#lib/world-creation/receipt.js';
	import { storedWorldDid } from '#lib/motet/world-name.js';
	import type { StoredPreferences } from '#lib/motet/preferences.js';
	import MembershipShelf from './MembershipShelf.svelte';
	import WorldCards from './WorldCards.svelte';

	let {
		account,
		memberPlayEnabled,
		worlds,
		directory,
		reader
	}: {
		account: string;
		memberPlayEnabled: boolean;
		worlds: defs.World[];
		directory: defs.World[];
		reader?: StoredPreferences;
	} = $props();

	let created = $state.raw<defs.World | null>();
	const subscriptions = resource(() => account, preferences);

	const following = $derived(
		(subscriptions.data?.subscriptions ?? [])
			.filter((entry) => entry.following && !entry.scene && storedWorldDid(entry.world))
			.map((entry) => ({ did: entry.world, displayName: entry.worldName }))
	);

	onMount(() => {
		created = lastWorld(account);
	});
</script>

{#snippet cards(memberships?: HostedWorld[], onprivate?: (world: string) => void)}
	<WorldCards {worlds} {directory} {created} {following} {reader} {memberships} {onprivate} />
{/snippet}

{#if memberPlayEnabled}
	<MembershipShelf {account} children={cards} />
{:else}
	{@render cards()}
{/if}
{#if subscriptions.issue}
	<div role="status">
		Couldn’t load watched Worlds. <button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			onclick={() => subscriptions.refresh()}>Try again</button
		>
	</div>
{/if}
