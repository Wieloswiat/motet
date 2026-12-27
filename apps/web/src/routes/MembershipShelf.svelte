<script lang="ts">
	import { goto, onNavigate } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onDestroy, type Snippet } from 'svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import type { HostedWorld } from '#lib/member-play/api.js';
	import { prepareWorld } from '#lib/member-play/handoff.js';
	import { membershipDirectory } from '#lib/member-play/MemberWorlds.svelte';

	let {
		account,
		children
	}: {
		account: string;
		children: Snippet<[HostedWorld[] | undefined, (world: string) => void]>;
	} = $props();

	const directory = membershipDirectory(() => account);
	const page = $derived(directory.page);
	let opening: ReturnType<typeof prepareWorld>;
	let failed = $state(false);

	function cancel() {
		opening?.cancel();
		opening = undefined;
		failed = false;
	}

	onDestroy(cancel);

	// Home unmounts before the next page mounts. Release the choice only when
	// SvelteKit commits this navigation, not while it loads or preloads a page.
	onNavigate(({ type, to, shallow }) => {
		if (
			type === 'goto' &&
			!shallow &&
			to?.route.id === '/play/continue' &&
			!to.url.search &&
			!to.url.hash
		) {
			opening?.arrive();
			opening = undefined;
		} else cancel();
	});

	async function open(world: string) {
		cancel();

		if (!page?.worlds.some((entry) => entry.membersOnly && entry.did === world)) return;
		const choice = prepareWorld(account, world);
		opening = choice;

		try {
			await goto(resolve('/play/continue'), { refreshAll: true });
		} catch {
			if (opening === choice) failed = true;
		} finally {
			choice?.cancel();

			if (opening === choice) opening = undefined;
		}
	}

	function load(next?: string) {
		cancel();
		void directory.load(next);
	}

	function hide() {
		cancel();
		directory.hide();
	}
</script>

<div class="controls">
	{#if directory.busy}
		<span role="status">Checking memberships…</span>
	{:else if directory.issue === 'renew'}
		<span role="status">Update permissions to see memberships and invitations.</span>
		<RenewSession actor={account} />
	{:else if directory.issue === 'failed'}
		<span role="alert">Couldn’t load memberships.</span>
		<button
			class="m-button m-button--variant_outline"
			type="button"
			onclick={() => load(directory.cursor)}>Try again</button
		>
	{:else if page}
		{#if !page.worlds.length}
			<span role="status"
				>{page.cursor
					? 'No Worlds on this page.'
					: directory.cursor
						? 'No more memberships or invitations.'
						: 'No memberships or invitations yet.'}</span
			>
		{/if}
		{#if page.cursor}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => load(page?.cursor)}>Load more</button
			>
		{/if}
		<button class="m-button m-button--variant_text" type="button" onclick={() => load()}
			>{directory.cursor ? 'First page' : 'Refresh memberships'}</button
		>
	{:else}
		<button class="m-button m-button--variant_tonal" type="button" onclick={() => load()}>
			<span class="m-icon" aria-hidden="true">lock</span>Show memberships and invitations
		</button>
	{/if}
	{#if page || directory.busy || directory.issue}
		<button class="m-button m-button--variant_text" type="button" onclick={hide}
			>{directory.busy ? 'Cancel' : 'Hide memberships'}</button
		>
	{/if}
	{#if page && failed}<span role="alert">Couldn’t open that World. Try again.</span>{/if}
</div>

{@render children(page?.worlds, open)}

<style>
	.controls {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		color: var(--ink-muted);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
