<script lang="ts">
	import { resolve } from '$app/paths';
	import { setActivityVisit } from '#lib/activity/automatic.svelte.js';
	import Activity from '#lib/activity/Activity.svelte';
	import MemberActivity from '#lib/activity/MemberActivity.svelte';
	import { messages, type Filter } from '#lib/inbox/client.js';
	import { onAccountLeave, onSafetyChange, resource } from '#lib/inbox/resource.svelte.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import Entry from './Entry.svelte';

	let { did, memberPlayEnabled = false }: { did: string; memberPlayEnabled?: boolean } = $props();
	const prefs = localPreferences();

	setActivityVisit({ fresh: !import.meta.env.SSR && !document.hidden });

	const filters = [
		['all', 'All', 'inbox'],
		['needs', 'Needs you', 'front_hand'],
		['player', 'Playing', 'theater_comedy'],
		['watching', 'Watching', 'visibility'],
		['unread', 'Unread', 'mark_chat_unread']
	] as const;

	let filter = $state<Filter>('all');
	let cursors = $state<string[]>([]);
	let activityVersion = $state(0);
	const heading = $derived(filter === 'all' ? 'Inbox' : filters.find(([id]) => filter === id)?.[1]);

	const inbox = resource(
		() => did,
		(actor, signal) => messages(actor, signal, filter, cursors.at(-1))
	);

	$effect(() =>
		onSafetyChange(() => {
			// A muted post may have been the cursor for this page.
			cursors = [];
			inbox.invalidate();
		})
	);

	// SafetyReader closes permanently on account departure. Reopen it only after
	// the Inbox has confirmed this same reader on refresh.
	let left = $state(false);

	$effect(() => onAccountLeave(() => (left = true)));

	let now = $state(Date.now());

	$effect(() => {
		if (!inbox.data?.items.some((item) => item.createdAt)) return;
		now = Date.now();
		const timer = window.setInterval(() => (now = Date.now()), 60_000);

		return () => window.clearInterval(timer);
	});

	const groups = $derived([
		{
			title: filter === 'needs' ? 'Replies and mentions' : 'Needs you',
			items: inbox.data?.items.filter((item) => item.kind === 'reply' || item.kind === 'mention')
		},
		{ title: 'New activity', items: inbox.data?.items.filter((item) => item.kind === 'post') }
	]);

	let title: HTMLHeadingElement;

	async function select(next: Filter, pages: string[] = []) {
		filter = next;
		cursors = pages;
		activityVersion++;
		await inbox.refresh();

		if (inbox.data) left = false;
		title?.focus();
	}
</script>

<div class="inbox">
	<nav class="m-page__panel filters" aria-label="Inbox filters">
		{#each filters as [id, label, icon] (id)}
			{@const count = inbox.data?.counts[id]}
			<button
				class="m-page__navItem"
				type="button"
				disabled={inbox.busy}
				aria-current={filter === id ? 'true' : undefined}
				onclick={() => select(id)}
			>
				<span class="m-icon" aria-hidden="true">{icon}</span>
				<span>{label}</span>
				{#if count}<span
						class="m-count"
						title={id === 'needs' ? 'Unread replies and mentions' : 'Unread posts'}>{count}</span
					>{/if}
			</button>
		{/each}
		<hr />
		<a
			class="m-page__navItem"
			data-sveltekit-preload-data="false"
			href={resolve('/settings#notifications')}
		>
			<span class="m-icon" aria-hidden="true">tune</span> Notification settings
		</a>
	</nav>

	<section aria-labelledby="inbox-heading">
		<header>
			<h1 id="inbox-heading" bind:this={title} tabindex="-1">{heading}</h1>
			<button
				class="m-button m-button--variant_text"
				type="button"
				title="Public posts across all filters"
				disabled={inbox.busy || !inbox.data?.counts.all}
				onclick={() => {
					cursors = [];
					void inbox.refresh({ all: true, read: true });
				}}
			>
				<span class="m-icon" aria-hidden="true">done_all</span>{memberPlayEnabled
					? 'Mark all public posts as read'
					: 'Mark all posts as read'}
			</button>
		</header>
		{#if !left && inbox.active}
			<SafetyReader actor={did}>
				{#if memberPlayEnabled && !cursors.length && (filter === 'all' || filter === 'needs' || filter === 'unread')}
					{#key activityVersion}
						<MemberActivity actor={did} {filter} />
					{/key}
				{/if}
				{#if !cursors.length && (filter === 'all' || filter === 'needs')}
					{#key activityVersion}
						<Activity actor={did} surface="inbox" needs={filter === 'needs'} />
					{/key}
				{/if}
				<p role="status">{inbox.status}</p>
				{#each groups as group (group.title)}
					{#if group.items?.length}
						<div>
							<h2>{group.title}</h2>
							{#each group.items as item (item.id)}
								<Entry
									{item}
									{now}
									busy={inbox.busy}
									save={inbox.refresh}
									date={item.createdAt ? prefs.dateLabel(item.createdAt) : undefined}
								/>
							{/each}
						</div>
					{/if}
				{/each}
			</SafetyReader>
		{/if}
		{#if inbox.issue}
			<p role="alert">{inbox.issue}</p>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => select(filter)}>Refresh</button
			>
		{:else if inbox.data}
			{#if !inbox.data.items.length}
				<p class="empty">
					{filter === 'unread'
						? 'No unread public posts.'
						: filter === 'needs'
							? 'No public replies or mentions.'
							: 'No public posts.'}
				</p>
			{/if}
			{#if cursors.length || inbox.data.cursor}
				<nav class="pages" aria-label="Inbox pages">
					<button
						type="button"
						class="m-button m-button--variant_text"
						disabled={inbox.busy || !cursors.length}
						onclick={() => select(filter, cursors.slice(0, -1))}>Previous</button
					>
					<span>Page {cursors.length + 1}</span>
					<button
						type="button"
						class="m-button m-button--variant_text"
						disabled={inbox.busy || !inbox.data.cursor}
						onclick={() => inbox.data?.cursor && select(filter, [...cursors, inbox.data.cursor])}
						>Next</button
					>
				</nav>
			{/if}
		{/if}
	</section>
</div>

<style>
	.inbox {
		display: flex;
		gap: 24px 32px;
		align-items: start;
		flex-wrap: wrap;
	}
	.filters {
		flex: 1 1 220px;
		max-width: 280px;
	}
	hr {
		width: 100%;
		border: 0;
		border-top: 1px solid var(--line);
		margin: 6px 0;
	}
	section {
		flex: 999 1 560px;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 20px;
	}
	section > button {
		justify-self: start;
	}
	header,
	.pages {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		flex-wrap: wrap;
	}
	h1 {
		margin: 0;
		font: 600 26px/32px var(--font-ui);
		scroll-margin-top: calc(var(--chrome-offset) + 32px);
	}
	h2,
	p {
		margin: 0;
		color: var(--ink-muted);
	}
	h2 {
		padding-inline: 14px;
		margin-bottom: 4px;
		font: 600 13px/18px var(--font-ui);
	}
	p {
		font: 400 14px/20px var(--font-ui);
	}
	.empty {
		padding: 12px 14px;
	}
	p:empty {
		display: none;
	}
	@media (max-width: 899px) {
		.filters {
			max-width: 100%;
			flex-direction: row;
			flex-basis: 100%;
			overflow-x: auto;
			overscroll-behavior-inline: contain;
			scrollbar-width: thin;
			padding: 4px;
			gap: 4px;
		}
		.filters .m-page__navItem {
			flex: none;
			width: auto;
			white-space: nowrap;
			gap: 8px;
		}
		.m-count {
			margin-inline-start: 4px;
		}
		hr {
			display: none;
		}
	}
</style>
