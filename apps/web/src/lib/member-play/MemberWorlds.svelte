<script module lang="ts">
	import { at_motet_pilot_listmemberworlds as listing } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { activeReader } from '#lib/inbox/resource.svelte.js';
	import { isString } from '#lib/text.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { storedWorldDid, worldLabel, worldHandle } from '#lib/motet/world-name.js';

	export const membershipRoles = new Map([
		['owner', { label: 'Owner', icon: 'shield_person' }],
		['member', { label: 'Member', icon: 'person' }],
		['invited', { label: 'Invitation', icon: 'mail' }]
	]);

	// Home and the private picker each get a fresh, initially hidden directory.
	export function membershipDirectory(actor: () => string) {
		let page = $state.raw<listing.ListMemberWorldsOutput>();
		let pending = $state.raw<AbortController>();
		let issue = $state<'renew' | 'failed'>();
		let cursor = $state<string>();
		const left = clearOnLeave(hide);
		const active = activeReader(actor);

		function hide() {
			pending?.abort();
			pending = undefined;
			page = undefined;
			cursor = undefined;
			issue = undefined;
		}

		$effect(() => {
			actor();

			if (active()) return hide;
		});

		async function load(next?: string) {
			if (pending || left.aborted || !active()) return;
			const account = actor();
			const request = new AbortController();
			pending = request;
			cursor = next;
			page = undefined;
			issue = undefined;

			try {
				const result = await procedure<
					listing.ListMemberWorldsInput,
					listing.ListMemberWorldsOutput
				>(
					listing.ListMemberWorldsNsid,
					{ cursor: next },
					AbortSignal.any([request.signal, AbortSignal.timeout(15000)]),
					account
				);

				if (request.signal.aborted || actor() !== account || !active()) return;

				// A contradictory audience for the same DID could turn a private card into a public link.
				const { worlds } = result;

				if (
					!Array.isArray(worlds) ||
					worlds.length > 16 ||
					new Set(worlds.map(({ did }) => did)).size !== worlds.length
				)
					throw new Error('Unconfirmed World list');

				for (const { did, status, membersOnly, displayName, handle } of worlds) {
					if (
						!storedWorldDid(did) ||
						!membershipRoles.has(status) ||
						(membersOnly !== true && membersOnly !== false) ||
						(displayName !== undefined && !isString(displayName)) ||
						(handle !== undefined && !isString(handle))
					)
						throw new Error('Unconfirmed World membership');
				}

				page = result;
			} catch (error) {
				if (request.signal.aborted || actor() !== account || !active()) return;

				if (
					error instanceof XrpcError &&
					(error.status === 401 || error.error === 'AuthRequired')
				) {
					window.dispatchEvent(new Event('motet:stale-account'));

					return;
				}

				issue =
					error instanceof XrpcError && error.error === 'OAuthSessionRequired' ? 'renew' : 'failed';
			} finally {
				if (!request.signal.aborted) pending = undefined;
			}
		}

		return {
			load,
			hide,
			get active() {
				return active();
			},
			get page() {
				return page;
			},
			get cursor() {
				return cursor;
			},
			get busy() {
				return !!pending;
			},
			get issue() {
				return issue;
			}
		};
	}
</script>

<script lang="ts">
	import RenewSession from '#lib/components/RenewSession.svelte';
	import type { HostedWorld } from './api.js';

	let {
		actor,
		onselect,
		disabled
	}: { actor: string; onselect: (world: HostedWorld) => void; disabled: boolean } = $props();

	const directory = membershipDirectory(() => actor);
	const page = $derived(directory.page);
</script>

<section aria-label="Your Worlds and invitations" aria-busy={directory.busy}>
	{#if page}
		{#if !page.worlds.length}
			<p role="status">
				{page.cursor
					? 'No Worlds on this page.'
					: directory.cursor
						? 'No more Worlds or invitations.'
						: 'No memberships or invitations yet.'}
			</p>
		{/if}
		{#each page.worlds as item (item.did)}
			{@const handle = worldHandle(item)}
			<button class="m-page__navItem row" type="button" {disabled} onclick={() => onselect(item)}>
				<span class="m-icon" aria-hidden="true">{item.membersOnly ? 'lock' : 'public'}</span>
				<span>
					<strong><bdi>{worldLabel(item)}</bdi></strong>
					{#if item.displayName && handle}<small><bdi>@{handle}</bdi></small>
					{:else if !handle}<small><bdi>{item.did}</bdi></small>{/if}
					<small class:invited={item.status === 'invited'}
						>{item.membersOnly ? 'Members only' : 'Public'} · {membershipRoles.get(item.status)
							?.label}</small
					>
				</span>
				<span class="m-icon" aria-hidden="true"
					>{item.status === 'invited' ? 'mail' : 'chevron_right'}</span
				>
			</button>
		{/each}
	{:else if directory.issue === 'renew'}
		<p role="status">Update permissions to see memberships and invitations.</p>
		<RenewSession {actor} {disabled} />
	{:else if directory.issue === 'failed'}
		<p role="alert">Couldn’t load your Worlds.</p>
	{/if}
	<div class="actions">
		{#if directory.busy}
			<span role="status">Checking…</span>
		{:else if directory.issue === 'failed'}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				{disabled}
				onclick={() => directory.load(directory.cursor)}>Try again</button
			>
		{:else if !directory.issue}
			{#if page?.cursor}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					{disabled}
					onclick={() => directory.load(page?.cursor)}>More Worlds</button
				>
			{/if}
			<button
				class={page ? 'm-button m-button--variant_text' : 'm-button m-button--variant_filled'}
				type="button"
				{disabled}
				onclick={() => directory.load()}
			>
				{page
					? directory.cursor
						? 'First page'
						: 'Refresh Worlds'
					: 'Show my Worlds and invitations'}
			</button>
		{/if}
		{#if directory.busy || page || directory.issue}
			<button type="button" class="m-button m-button--variant_text" onclick={directory.hide}
				>{directory.busy ? 'Cancel' : 'Hide Worlds'}</button
			>
		{/if}
	</div>
</section>

<style>
	section {
		display: grid;
		gap: 8px;
		grid-template-columns: minmax(0, 1fr);
		width: 100%;
		justify-items: start;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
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
		display: block;
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
	.invited {
		color: var(--ink);
		font-weight: 600;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
