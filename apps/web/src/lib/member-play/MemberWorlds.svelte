<script lang="ts">
	import { onDestroy } from 'svelte';
	import { at_motet_pilot_listmemberworlds as listing } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { worldLabel, worldHandle } from '#lib/motet/world-name.js';
	import type { HostedWorld } from './api.js';

	let {
		actor,
		onselect,
		disabled
	}: { actor: string; onselect: (world: HostedWorld) => void; disabled: boolean } = $props();

	let worlds = $state.raw<HostedWorld[]>();
	let cursor = $state<string>();
	let issue = $state('');
	let renew = $state(false);
	let busy = $state(false);
	const controller = new AbortController();

	onDestroy(() => controller.abort());

	async function load(next?: string): Promise<void> {
		if (busy || disabled) return;
		busy = true;
		renew = false;
		issue = '';
		worlds = undefined;
		cursor = undefined;

		try {
			const page = await procedure<listing.ListMemberWorldsInput, listing.ListMemberWorldsOutput>(
				listing.ListMemberWorldsNsid,
				{ cursor: next },
				controller.signal
			);

			if (controller.signal.aborted) return;
			worlds = page.worlds;
			cursor = page.cursor;
		} catch (error) {
			if (controller.signal.aborted) return;

			if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') {
				renew = true;
			} else {
				issue = 'Couldn’t load your Worlds. Try again or enter a World ID below.';
			}
		} finally {
			if (!controller.signal.aborted) busy = false;
		}
	}
</script>

<section aria-label="Your Worlds and invitations" aria-busy={busy}>
	{#if worlds}
		{#if !worlds.length}
			<p>{cursor ? 'No Worlds on this page.' : 'No more Worlds or invitations.'}</p>
		{/if}
		{#each worlds as item (item.did)}
			{@const handle = worldHandle(item)}
			<button class="m-page__navItem row" type="button" {disabled} onclick={() => onselect(item)}>
				<span class="m-icon" aria-hidden="true">{item.membersOnly ? 'lock' : 'public'}</span>
				<span
					><strong><bdi>{worldLabel(item)}</bdi></strong>
					<small
						>{#if item.displayName && handle}<bdi>@{handle}</bdi> ·
						{:else if !handle}<bdi>{item.did}</bdi> ·
						{/if}{item.membersOnly ? 'Members only' : 'Public'} · {item.status === 'owner'
							? 'Owner'
							: item.status === 'member'
								? 'Member'
								: 'Invitation'}</small
					>
				</span>
				<span class="m-icon" aria-hidden="true">chevron_right</span>
			</button>
		{/each}
		{#if cursor}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				{disabled}
				onclick={() => load(cursor)}>More Worlds</button
			>
		{/if}
	{/if}
	{#if renew}
		<p role="status">
			Motet needs permission from your account provider to list your Worlds and invitations.
		</p>
		<RenewSession {actor} {disabled} />
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	<button
		class={worlds || renew
			? 'm-button m-button--variant_text'
			: 'm-button m-button--variant_filled'}
		type="button"
		disabled={disabled || busy}
		onclick={() => load()}
	>
		{busy ? 'Checking…' : worlds ? 'Refresh Worlds' : 'Show my Worlds and invitations'}
	</button>
</section>

<style>
	section {
		display: grid;
		gap: 10px;
		grid-template-columns: minmax(0, 1fr);
		width: 100%;
		justify-items: start;
	}
	.row {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		gap: 12px;
		align-items: center;
		width: 100%;
		overflow-wrap: anywhere;
		text-align: start;
		border-bottom: 1px solid var(--line);
		padding-block: 14px;
		white-space: normal;
		height: auto;
	}
	strong {
		display: block;
		font-size: 17px;
		line-height: 1.35;
	}
	small {
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
