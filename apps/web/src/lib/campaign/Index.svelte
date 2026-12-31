<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { limit, pinLimit, sections, writable, type Book, type Entry } from './api.js';
	import { answers, type Period } from './schedule.js';
	import Sessions from './Sessions.svelte';

	let {
		book,
		section = $bindable(),
		search = $bindable(),
		period = $bindable(),
		onopen,
		oncreate
	}: {
		book: Book;
		section: string;
		search: string;
		period: Period | undefined;
		onopen: (id: string) => void;
		oncreate: (kind: string) => void;
	} = $props();

	const prefs = localPreferences();
	const gm = $derived(book.audience === 'gm');
	const groups = $derived(gm ? [{ label: 'GM notes', kinds: ['note'] }] : sections);
	const current = $derived(groups.find((group) => group.label === section) ?? groups[0]);

	const items = $derived(
		book.entries.filter(({ content }) => current.kinds.includes(content.kind))
	);

	const filter = $derived(search.trim().normalize().toLowerCase());

	const results = $derived(
		items.filter(
			({ content }) =>
				!filter ||
				[content.title, content.fromName, content.toName].some((field) =>
					field?.normalize().toLowerCase().includes(filter)
				)
		)
	);

	const sessions = $derived(current.label === 'Sessions');

	const announcements = $derived(current.label === 'Announcements');

	const pins = $derived(
		book.entries
			.filter(({ content }) => content.pinned)
			.sort(newest)
			.slice(0, pinLimit)
	);

	function newest(a: Entry, b: Entry) {
		return a.revision === b.revision ? 0 : a.revision > b.revision ? -1 : 1;
	}

	const ordered = $derived.by(() => {
		if (announcements)
			return results.toSorted(
				(a, b) => Number(b.content.pinned) - Number(a.content.pinned) || newest(a, b)
			);

		if (sessions) return results;

		if (current.label === 'Locations')
			return results.toSorted((a, b) => a.content.title.localeCompare(b.content.title));

		return results.toSorted((a, b) => (a.content.date ?? 'z').localeCompare(b.content.date ?? 'z'));
	});
</script>

{#snippet rows(entries: Entry[])}
	<ol>
		{#each entries as entry (entry.id)}
			{@const item = entry.content}
			<li>
				<button type="button" class="m-page__navItem row" onclick={() => onopen(entry.id)}>
					<span>
						<span class="m-meta">
							{#if item.startsAt}
								{@const mine = entry.attendance.find((rsvp) => rsvp.member === book.actor)?.answer}
								<time datetime={item.startsAt}>{prefs.dateLabel(item.startsAt)}</time>
								· {entry.attendance.filter((rsvp) => rsvp.answer === 'yes').length} going · Your RSVP:
								{answers.find(([answer]) => answer === mine)?.[1] ?? 'No reply'}
							{:else}
								<span class="kind">{item.pinned ? 'Pinned' : item.kind}</span>
								{#if item.date}<time datetime={item.date}>{item.date}</time>{/if}
							{/if}
						</span>
						<strong><bdi>{item.title}</bdi></strong>
						{#if item.fromName}<span><bdi>{item.fromName}</bdi> → <bdi>{item.toName}</bdi></span
							>{/if}
						{#if item.kind === 'journal'}<span class="m-meta"
								>{entry.author === book.actor ? 'You' : entry.author}</span
							>{/if}
					</span>
					<span class="m-icon" aria-hidden="true">chevron_right</span>
				</button>
			</li>
		{/each}
	</ol>
{/snippet}

{#if !announcements && pins.length}
	<section aria-label="Pinned announcements">
		<h3>Pinned announcements</h3>
		{@render rows(pins)}
	</section>
{/if}

<div class="contents">
	{#if !gm}
		<nav aria-label="Campaign sections">
			{#each groups as group (group.label)}
				<button
					type="button"
					class="m-page__navItem"
					aria-current={current === group ? 'page' : undefined}
					onclick={() => {
						section = group.label;
						period = undefined;
						search = '';
					}}
				>
					{group.label}
					<span class="m-meta"
						>{book.entries.filter((entry) => group.kinds.includes(entry.content.kind)).length}</span
					>
				</button>
			{/each}
		</nav>
	{/if}
	<section>
		<header>
			<h2>{current.label}</h2>
			{#if book.entries.length < limit}
				{#each current.kinds as kind (kind)}
					{#if writable(book, kind)}
						<button
							class="m-button m-button--variant_outline m-button--size_sm"
							type="button"
							onclick={() => oncreate(kind)}
							><span class="m-icon" aria-hidden="true">add</span>New {kind === 'note'
								? 'GM note'
								: kind}</button
						>
					{/if}
				{/each}
			{/if}
		</header>
		{#if !book.archived && book.entries.length >= limit}<p>
				This collection is full. Delete an entry to make room.
			</p>{/if}
		{#if items.length > 1 || search}
			<div class="m-input__root">
				<span class="m-input__addon" data-side="start"
					><span class="m-icon" aria-hidden="true">search</span></span
				>
				<input
					class="m-input__control"
					type="search"
					aria-label="Filter entries"
					placeholder="Filter by title or name"
					autocomplete="off"
					autocorrect="off"
					spellcheck="false"
					bind:value={search}
				/>
			</div>
		{/if}
		{#if filter && !ordered.length}<p role="status">No matching entries.</p>
		{:else if sessions}
			<Sessions
				entries={ordered}
				{rows}
				zone={prefs.current.zone}
				bind:period
				filtered={!!filter}
			/>
		{:else if ordered.length}{@render rows(ordered)}
		{:else}<p>
				{current.label === 'Timeline'
					? 'No chapters or events yet.'
					: `No ${current.label === 'GM notes' ? current.label : current.label.toLowerCase()} yet.`}
			</p>{/if}
	</section>
</div>

<style>
	.contents {
		display: flex;
		flex-wrap: wrap;
		gap: 24px;
		align-items: flex-start;
	}
	nav {
		flex: 1 1 190px;
		display: grid;
		gap: 4px;
	}
	nav button {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
	}
	nav button[aria-current] {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
	}
	section {
		flex: 4 1 500px;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	header {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	h2 {
		font: 600 22px/28px var(--font-ui);
		margin-inline-end: auto;
	}
	h3 {
		font: var(--text-ui-label);
		color: var(--ink-muted);
	}
	ol {
		list-style: none;
		padding: 0;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: 12px;
		align-items: center;
		height: auto;
		width: 100%;
		text-align: start;
		padding: 14px 10px;
		border-bottom: 1px solid var(--line);
	}
	.row,
	.m-meta {
		white-space: normal;
		overflow-wrap: anywhere;
	}
	.m-meta {
		flex-wrap: wrap;
	}
	.kind {
		text-transform: capitalize;
	}
	strong {
		display: block;
		font: 600 18px/24px var(--font-ui);
	}
	@media (max-width: 780px) {
		nav {
			display: flex;
			flex-wrap: wrap;
		}
		nav button {
			font-size: 14px;
			min-height: 36px;
			padding: 4px 8px;
		}
	}
</style>
