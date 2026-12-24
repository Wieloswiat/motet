<script lang="ts">
	import { onDestroy, type Snippet } from 'svelte';
	import { at_motet_pilot_listmemberworlds as listing } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import type { HostedWorld } from '#lib/member-play/api.js';
	import { membershipRoles } from './HomeCard.svelte';

	let {
		account,
		children
	}: {
		account: string;
		children: Snippet<[HostedWorld[] | undefined]>;
	} = $props();

	let page = $state.raw<listing.ListMemberWorldsOutput>();
	let pending = $state.raw<AbortController>();
	let issue = $state<'renew' | 'failed'>();
	let cursor = $state<string>();

	// Home destroys this subtree synchronously when the account leaves, including pagehide.
	onDestroy(() => pending?.abort());

	function hide() {
		pending?.abort();
		pending = undefined;
		page = undefined;
		cursor = undefined;
		issue = undefined;
	}

	async function load(next?: string) {
		if (pending) return;
		const request = new AbortController();
		pending = request;
		cursor = next;
		page = undefined;
		issue = undefined;

		try {
			const result = await procedure<listing.ListMemberWorldsInput, listing.ListMemberWorldsOutput>(
				listing.ListMemberWorldsNsid,
				{ cursor: next },
				AbortSignal.any([request.signal, AbortSignal.timeout(15000)]),
				account
			);

			if (request.signal.aborted) return;

			if (
				result.worlds.some(
					({ membersOnly, status }) =>
						(membersOnly !== true && membersOnly !== false) || !membershipRoles.has(status)
				)
			)
				throw new Error('Unconfirmed World membership');
			page = result;
		} catch (error) {
			if (request.signal.aborted) return;

			if (error instanceof XrpcError && error.status === 401) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			issue =
				error instanceof XrpcError && error.error === 'OAuthSessionRequired' ? 'renew' : 'failed';
		} finally {
			if (!request.signal.aborted) pending = undefined;
		}
	}
</script>

<div class="controls">
	{#if pending}
		<span role="status">Checking memberships…</span>
	{:else if issue === 'renew'}
		<span role="status">Update permissions to see memberships and invitations.</span>
		<RenewSession actor={account} />
	{:else if issue === 'failed'}
		<span role="alert">Couldn’t load memberships.</span>
		<button class="m-button m-button--variant_outline" type="button" onclick={() => load(cursor)}
			>Try again</button
		>
	{:else if page}
		{#if !page.worlds.length}
			<span role="status"
				>{page.cursor
					? 'No Worlds on this page.'
					: cursor
						? 'No more memberships or invitations.'
						: 'No memberships or invitations here.'}</span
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
			>{cursor ? 'First page' : 'Refresh memberships'}</button
		>
	{:else}
		<button class="m-button m-button--variant_outline" type="button" onclick={() => load()}>
			<span class="m-icon" aria-hidden="true">lock</span>Show memberships and invitations
		</button>
	{/if}
	{#if page || pending || issue}
		<button class="m-button m-button--variant_text" type="button" onclick={hide}
			>{pending ? 'Cancel' : 'Hide memberships'}</button
		>
	{/if}
</div>

{@render children(page?.worlds)}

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
