<script lang="ts">
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { activeReader } from '#lib/inbox/resource.svelte.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import { campaign, type Entry } from './api.js';

	let {
		actor,
		world,
		membersOnly,
		filters,
		onDenied
	}: {
		actor: string;
		world: string;
		membersOnly: boolean;
		filters?: Filters;
		onDenied?: () => void;
	} = $props();

	let entries = $state.raw<Entry[]>();
	let pending = $state.raw<AbortController>();
	let issue = $state('');
	let renew = $state(false);
	const active = activeReader(() => actor, clear);
	const scope = $derived(active() ? { actor, world, membersOnly, filters } : undefined);

	// A new visit or account requires a new click, even when returning to the same World.
	$effect.pre(() => {
		if (scope) return clear;
	});

	function clear() {
		pending?.abort();
		pending = undefined;
		entries = undefined;
		issue = '';
		renew = false;
	}

	async function check() {
		if (!scope || pending || document.hidden) return;
		clear();
		const visit = scope;
		pending = new AbortController();
		const { signal } = pending;
		const current = () => !signal.aborted && !document.hidden && scope === visit;

		try {
			const result = await campaign(
				{ actor, world, membersOnly, audience: 'members', action: 'pinned' },
				signal
			);

			if (!current()) return;
			entries = result.entries.filter(
				({ author, content }) =>
					!filters ||
					visibility(filters, { author, text: `${content.title} ${content.body}` }) === 'show'
			);
		} catch (error) {
			if (!current()) return;
			const fault = error instanceof XrpcError ? error : undefined;

			if (fault?.status === 401 || fault?.error === 'AuthRequired') {
				window.dispatchEvent(new Event('motet:stale-account'));
			} else if (fault?.error === 'OAuthSessionRequired') {
				renew = true;
			} else if (fault?.status === 403 || fault?.status === 404) {
				issue = 'Only current World members can read announcements.';
				onDenied?.();
			} else issue = 'Couldn’t load announcements. Try again.';
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}
</script>

{#if scope}
	<div class="pins" aria-busy={!!pending}>
		<div class="actions">
			{#if !pending}
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					onclick={check}
				>
					<span class="m-icon" aria-hidden="true">lock</span>
					{entries ? 'Refresh announcements' : 'Check member announcements'}
				</button>
			{/if}
			{#if pending || entries || issue || renew}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={clear}>{pending ? 'Cancel' : 'Hide announcements'}</button
				>
			{/if}
		</div>
		{#if pending}<p role="status">Checking announcements…</p>
		{:else if renew}<RenewSession {actor} />
		{:else if issue}<p role="alert">{issue}</p>
		{:else if entries}
			<section aria-label="Pinned announcements" translate="no">
				{#each entries as { id, author, content } (id)}
					<article>
						<strong dir="auto">{content.title}</strong>
						<p class="m-field__help">Pinned · Members only · {author === actor ? 'You' : author}</p>
						{#if content.body}<p dir="auto">{content.body}</p>{/if}
					</article>
				{:else}<p role="status">No pinned announcements to show.</p>{/each}
			</section>
		{/if}
	</div>
{/if}

<style>
	.pins,
	section,
	article {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		min-width: 0;
		overflow-wrap: anywhere;
		font: var(--text-ui-body);
		color: var(--ink);
	}
	.actions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px;
	}
	button {
		max-width: 100%;
		height: auto;
		min-height: 40px;
		white-space: normal;
	}
	article {
		padding: 12px;
		background: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
	}
	strong {
		font: var(--text-ui-title);
	}
	p {
		margin: 0;
	}
	p[dir] {
		white-space: pre-wrap;
	}
</style>
