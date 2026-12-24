<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldPitch } from '#lib/world-management/recruiting.js';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import { at_motet_pilot_page, type at_motet_pilot_search as search } from '@motet/lexicons';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import {
		storedWorldDid,
		validWorldHandle,
		worldLabel,
		worldHandle
	} from '#lib/motet/world-name.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { ownCharacter } from '../w/[world]/play/[scene]/public-draft.js';
	import { isSceneKey } from '../w/[world]/play/records.js';
	import { parameters, tabs, type Kind } from './search.js';
	import type { PageData } from './$types';

	let { data }: { data: Pick<PageData, 'filters' | 'groups' | 'paged' | 'yours'> } = $props();
	const filters = $derived(data.filters);
	const preferences = localPreferences();
	const all = $derived(filters.kind === 'all');

	const total = $derived(
		data.groups.reduce((n, group) => n + (group.worlds?.length ?? group.hits?.length ?? 0), 0)
	);

	const partial = $derived(data.groups.some((group) => group.cursor || group.error));

	const pattern = $derived.by(() => {
		if (!filters.q || filters.issue) return null;
		const terms = filters.exact ? [filters.q] : filters.q.split(/\s+/);
		const literals = terms.map((term) => term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));

		return new RegExp(`(${literals.join('|')})`, 'iu');
	});

	function link(kind: Kind, hit: search.Hit) {
		if (kind === 'people' || kind === 'characters') {
			if (!storedWorldDid(hit.author)) return;
			const author = encodeURIComponent(hit.author);

			if (kind === 'people') return ['/profile/[author]', { author }] as const;
			const rkey = hit.uri.split('/').at(-1);

			if (rkey && ownCharacter(hit.author, hit.uri))
				return ['/characters/public/[author]/[rkey]', { author, rkey }] as const;

			return;
		}

		if (!storedWorldDid(hit.world)) return;
		const world = encodeURIComponent(hit.world);

		if (kind === 'lore') {
			const page = hit.uri.split('/').at(-1);

			if (
				page &&
				/^[234567ab][2-7a-z]{12}$/.test(page) &&
				hit.uri === `at://${hit.world}/${at_motet_pilot_page.PageNsid}/${page}`
			) {
				return [`/w/[world]/lore?page=${page}`, { world }] as const;
			}

			return;
		}

		if (!hit.scene || !isSceneKey(hit.scene)) return;
		const target = { world, scene: encodeURIComponent(hit.scene) };

		return hit.place
			? ([`/w/[world]/play/[scene]?from=${hit.place.epoch}:${hit.place.seq}`, target] as const)
			: (['/w/[world]/play/[scene]', target] as const);
	}
</script>

{#snippet highlight(text: string)}
	{#if pattern}
		{#each text.split(pattern) as part, index (index)}{#if index % 2}<mark>{part}</mark
				>{:else}{part}{/if}{/each}
	{:else}{text}{/if}
{/snippet}

<div class="row">
	<p role="status">
		{#if total || !partial}
			{total}{partial ? '+' : ''} public {total === 1 && !partial ? 'result' : 'results'}{data.paged
				? ' on this page'
				: ''}{filters.q ? ` for “${filters.q}”` : ''}
		{:else}Public results{/if}
	</p>
	{#if filters.kind !== 'worlds'}
		<label class="sort m-field__label"
			>Sort
			<select
				class="m-select__trigger"
				name="sort"
				value={filters.sort}
				onchange={(e) => e.currentTarget.form?.requestSubmit()}
			>
				<option value="relevance">Relevance</option>
				<option value="newest">Newest</option>
				<option value="oldest">Oldest</option>
			</select>
		</label>
	{/if}
</div>
{#if !total && !partial}
	<p>
		{data.paged
			? 'No more results.'
			: filters.kind === 'worlds' &&
				  !filters.q &&
				  !filters.world &&
				  !filters.language.length &&
				  !filters.genre.length
				? 'No public Worlds yet.'
				: 'Try fewer words or clear the filters.'}
	</p>
{/if}
{#each data.groups as group (group.kind)}
	{@const tab = tabs[group.kind]}
	{#if group.error}
		<p role="alert">
			{#if group.error === 'invalid'}Check your {tab.label.toLowerCase()} search or
				<a href={resolve('/search')}>start again</a>.
			{:else}{tab.label} couldn’t be loaded.
				<a href={resolve(`/search?${parameters(filters, group.kind)}`)} data-sveltekit-reload
					>Try again</a
				>{/if}
		</p>
	{:else if group.worlds?.length || group.hits?.length}
		<section aria-label={tab.label}>
			<div class="row">
				<h2><span class="m-icon" aria-hidden="true">{tab.icon}</span>{tab.label}</h2>
				{#if all && group.cursor}
					<a
						class="m-button m-button--variant_text m-button--size_sm"
						href={resolve(`/search?${parameters(filters, group.kind)}`)}
						>All {tab.label.toLowerCase()}</a
					>
				{/if}
			</div>
			{#each group.worlds ?? [] as entry (entry.did)}
				{@const handle = worldHandle(entry)}
				{@const description = worldPitch(entry)}
				{@const language = entry.config?.language}
				<SafePost
					author={entry.did}
					text={[worldLabel(entry), description, entry.config?.genre].join(' ')}
					><a class="world" href={resolve('/w/[world]', { world: encodeURIComponent(entry.did) })}>
						<span class="cover" aria-hidden="true"><span class="m-icon">public</span></span>
						<span class="text">
							<strong><bdi>{@render highlight(worldLabel(entry))}</bdi></strong>
							<bdi class="address">{handle ? `@${handle}` : entry.did}</bdi>
							{#if description}<span class="prose" dir="auto">{@render highlight(description)}</span
								>{/if}
							<span class="meta">
								{#if entry.config?.archived}
									<span class="m-meta"
										><span class="m-icon m-icon--sm" aria-hidden="true">archive</span>Archived</span
									>
								{:else if entry.joinPolicy}<span class="m-meta"
										><span class="m-icon m-icon--sm" aria-hidden="true">how_to_reg</span
										>{entry.joinPolicy === 'open'
											? 'Open'
											: entry.joinPolicy === 'approval'
												? 'By application'
												: 'By invitation'}</span
									>{/if}
								{#if language}<span class="m-meta"
										><span class="m-icon m-icon--sm" aria-hidden="true">translate</span
										>{languages.find((l) => l.code === language)?.name ?? language}</span
									>{/if}
								{#if entry.config?.genre}<bdi>{entry.config.genre}</bdi>{/if}
								{#if data.yours && data.yours !== 'invalid' && data.yours.worlds.some((w) => w.did === entry.did)}<span
										class="m-meta"
										><span class="m-icon m-icon--sm" aria-hidden="true">person</span>You’ve posted
										here</span
									>{/if}
							</span>
						</span>
					</a></SafePost
				>
			{/each}
			{#each group.hits ?? [] as hit, i (i)}
				{@const href = link(group.kind, hit)}
				{@const author = validWorldHandle(hit.authorHandle) ? `@${hit.authorHandle}` : hit.author}
				{@const post = group.kind === 'posts'}
				{@const title = post ? hit.characterName || author || hit.title : hit.title}
				{#if href}
					<SafePost
						author={group.kind === 'lore' ? hit.world : hit.author}
						text={[title, author, hit.title, hit.worldName, hit.snippet].join(' ')}
						spoiler={hit.labeled}
					>
						{#if group.kind === 'lore'}
							<a class="hit lore" href={resolve(...href)}>
								<bdi class="address">{hit.worldName || hit.world}</bdi>
								<strong><bdi>{@render highlight(title)}</bdi></strong>
								{#if hit.createdAt}<time class="address" datetime={hit.createdAt}
										>{preferences.dateLabel(hit.createdAt)}</time
									>{/if}
							</a>
						{:else}
							<a class="hit" href={resolve(...href)}>
								<span class="m-avatar m-avatar--kind_account m-avatar--size_md" aria-hidden="true">
									{#if group.kind === 'scenes'}<span class="m-icon">auto_stories</span>{:else}{title
											.match(/^@?(.)/u)?.[1]
											?.toUpperCase()}{/if}
								</span>
								<span class="text">
									<span
										><strong><bdi>{@render highlight(title)}</bdi></strong>
										{#if author && title !== author}<bdi class="address">{author}</bdi>{/if}
									</span>
									{#if hit.snippet}<span class="prose" dir="auto"
											>{@render highlight(hit.snippet)}</span
										>{/if}
									<span class="meta">
										{#if hit.world}<span class="m-meta"
												><span class="m-icon m-icon--sm" aria-hidden="true">public</span><bdi
													>{hit.worldName || hit.world}</bdi
												></span
											>{/if}
										{#if post}<span class="m-meta"
												><span class="m-icon m-icon--sm" aria-hidden="true">forum</span><bdi
													>{@render highlight(hit.title)}</bdi
												></span
											>{/if}
										{#if hit.lane}<span class="m-meta"
												><span class="m-icon m-icon--sm" aria-hidden="true"
													>{hit.lane === 'ic' ? 'theater_comedy' : 'chat'}</span
												>{hit.lane === 'ic' ? 'In character' : 'Out of character'}</span
											>{/if}
										{#if hit.archived}<span class="m-chip m-chip--kind_fact">Archived</span>{/if}
										{#if hit.createdAt}<time datetime={hit.createdAt}
												>{preferences.dateLabel(hit.createdAt)}</time
											>{/if}
									</span>
								</span>
							</a>
						{/if}</SafePost
					>
				{/if}
			{/each}
		</section>
	{/if}
	{#if !all && (data.paged || group.cursor)}
		<nav aria-label="Search pages" class="row">
			{#if data.paged}<a
					class="m-button m-button--variant_text"
					href={resolve(`/search?${parameters(filters)}`)}>First page</a
				>{/if}
			{#if group.cursor}<a
					class="m-button m-button--variant_outline"
					href={resolve(`/search?${parameters(filters, group.kind, group.cursor)}`)}
					>Next page<span class="m-icon" aria-hidden="true">arrow_forward</span></a
				>{/if}
		</nav>
	{/if}
{/each}

<style>
	.row,
	h2,
	.sort {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.row {
		justify-content: space-between;
	}
	.sort {
		flex-direction: row;
	}
	p {
		margin: 0;
		color: var(--ink-muted);
	}
	select {
		min-width: 145px;
		display: block;
	}
	section,
	.text {
		display: flex;
		flex-direction: column;
		gap: 6px;
		min-width: 0;
	}
	h2 {
		font: 600 15px/20px var(--font-ui);
		margin: 0 0 4px;
	}
	h2 .m-icon {
		color: var(--ink-muted);
	}
	mark {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
		border-radius: 3px;
	}
	.hit,
	.world {
		display: grid;
		grid-template-columns: 40px minmax(0, 1fr);
		gap: 12px;
		padding: 12px;
		margin-inline: -12px;
		border-radius: var(--radius-md);
		color: var(--ink);
		text-decoration: none;
	}
	.lore {
		grid-template-columns: minmax(0, 1fr);
		gap: 4px;
	}
	.world {
		grid-template-columns: 120px minmax(0, 1fr);
		border-radius: var(--radius-lg);
		padding: 0;
		gap: 0;
		overflow: hidden;
		border: 1px solid var(--line);
		margin: 0;
		corner-shape: var(--corner-shape);
	}
	.world .text {
		padding: 14px 16px;
	}
	.world strong {
		font: var(--display-weight, 600) calc(20px * var(--display-adjust, 1))/1.3 var(--font-display);
	}
	.cover {
		display: grid;
		place-items: center;
		min-height: 112px;
		background: linear-gradient(130deg, var(--accent-soft), var(--surface-quiet));
		color: var(--accent-ink);
	}
	.cover .m-icon {
		font-size: 38px;
	}
	.hit:hover,
	.world:hover {
		background: var(--surface-quiet);
	}
	.hit:focus-visible,
	.world:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.prose {
		font: 400 15.5px/1.55 var(--font-reading);
		display: -webkit-box;
		-webkit-line-clamp: 4;
		line-clamp: 4;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}
	.address,
	.meta {
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.hit strong + .address {
		margin-inline-start: 8px;
	}
	.meta {
		display: flex;
		align-items: center;
		gap: 4px 14px;
		flex-wrap: wrap;
	}
	.m-meta {
		white-space: normal;
		min-width: 0;
	}
	@media (max-width: 520px) {
		.world {
			grid-template-columns: 1fr;
		}
		.cover {
			min-height: 56px;
		}
		.cover .m-icon {
			font-size: 28px;
		}
	}
</style>
