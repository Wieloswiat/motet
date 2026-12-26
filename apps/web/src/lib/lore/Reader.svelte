<script lang="ts">
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_getlore, at_motet_pilot_loredefs as defs } from '@motet/lexicons';
	import { tick, untrack } from 'svelte';
	import { targetPath } from '#lib/links/targets.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import Article from './Article.svelte';
	import Editor from './Editor.svelte';
	import { article } from './article.js';
	import { ancestors, copyLink, pageLimit, pageTitle } from './pages.js';

	let {
		world,
		actor,
		lore,
		canEdit,
		create,
		parent,
		pinned,
		checking
	}: {
		world: string;
		actor?: string;
		lore: at_motet_pilot_getlore.GetLoreOutput;
		canEdit: boolean;
		create: boolean;
		parent?: string;
		pinned: boolean;
		checking: boolean;
	} = $props();

	const params = $derived({ world: encodeURIComponent(world) });
	const entry = $derived(lore.current);
	const index = $derived(new Map(lore.pages.map((p) => [p.page, p])));
	const latest = $derived(entry && index.get(entry.page));
	const older = $derived(!!entry && latest?.cid !== entry.cid);
	const blocks = $derived(article(entry?.body ?? ''));
	const headings = $derived(blocks.filter((block) => block.kind === 'heading'));
	const prefs = localPreferences();

	// Reaching the limit while a draft is open must not erase the draft.
	const fullAtStart = untrack(() => lore.pages.length >= pageLimit);

	let changing = $state.raw<{
		mode: 'suggest' | 'restore' | 'save';
		entry: defs.Entry;
		revision?: string;
	}>();

	let saved = $state(false);
	let panel = $state<'share' | 'history'>();
	const pageLink = $derived(link());
	const revisionLink = $derived(link(entry?.cid));
	let copied = $state.raw<Awaited<ReturnType<typeof copyLink>>>();
	let copying = $state(false);
	let articleElement: HTMLElement;
	const editing = $derived(actor && (create ? canEdit : changing));

	async function edit(value: boolean) {
		changing =
			value && entry
				? {
						mode: !canEdit ? 'suggest' : older ? 'restore' : 'save',
						entry,
						revision: latest?.cid
					}
				: undefined;
		await tick();
		articleElement.focus();
	}

	function link(version?: string, anchor = 'article') {
		if (!entry) return;

		return targetPath({ kind: 'lore', world, page: entry.page, version, anchor }) ?? undefined;
	}

	async function copy(path?: string) {
		if (copying || !path) return;
		copying = true;
		copied = await copyLink(path);
		copying = false;
	}
</script>

{#snippet links(title: string, pages: defs.Summary[])}
	{#if pages.length}
		<section class="links" aria-label={title}>
			<h2>{title}</h2>
			<div class="chips">
				{#each pages as page (page.page)}
					<a
						class="m-chip m-chip--kind_fact"
						href={resolve(`/w/[world]/lore?page=${encodeURIComponent(page.page)}#article`, params)}
					>
						<span class="m-icon" aria-hidden="true">menu_book</span><bdi
							>{pageTitle(page, index)}</bdi
						>
					</a>
				{/each}
			</div>
		</section>
	{/if}
{/snippet}

<article id="article" tabindex="-1" bind:this={articleElement}>
	{#if create && canEdit && fullAtStart}
		<h1>New lore page</h1>
		<p role="status">This World has reached its limit of {pageLimit} pages.</p>
	{:else if create && !canEdit}
		<h1>New lore page</h1>
		<p role="status">
			{!actor
				? 'Sign in to edit lore.'
				: checking
					? 'Checking editing access…'
					: 'Editing access required.'}
		</p>
		<a href={resolve('/w/[world]/lore', params)}>Back to lore</a>
	{:else if editing && actor}
		{#if changing && !saved && changing.revision !== latest?.cid}
			<p role="status" class="past">
				A newer revision is available. Your draft hasn’t changed.
				<a
					target="_blank"
					rel="noopener"
					href={resolve(
						`/w/[world]/lore?page=${encodeURIComponent(changing.entry.page)}#article`,
						params
					)}>Read latest in a new tab</a
				>
			</p>
		{/if}
		<Editor
			{world}
			{actor}
			{parent}
			pages={lore.pages}
			entry={changing?.entry}
			mode={changing?.mode ?? 'create'}
			onsaved={() => (saved = true)}
			oncancel={() => edit(false)}
		/>
	{:else if entry}
		<nav class="m-breadcrumb__root" aria-label="Breadcrumb">
			<ol class="m-breadcrumb__list">
				<li class="m-breadcrumb__item">
					<a class="m-breadcrumb__link" href={resolve('/w/[world]/lore', params)}>Lore</a><span
						class="m-icon m-breadcrumb__separator"
						aria-hidden="true">chevron_right</span
					>
				</li>
				{#each ancestors(entry, index) as parent (parent.page)}
					<li class="m-breadcrumb__item">
						<a
							class="m-breadcrumb__link"
							href={resolve(
								`/w/[world]/lore?page=${encodeURIComponent(parent.page)}#article`,
								params
							)}>{parent.title}</a
						><span class="m-icon m-breadcrumb__separator" aria-hidden="true">chevron_right</span>
					</li>
				{/each}
				<li class="m-breadcrumb__item">
					<span class="m-breadcrumb__current" aria-current="page">{entry.title}</span>
				</li>
			</ol>
		</nav>
		<h1 class="m-flanked" dir="auto">{entry.title}</h1>
		<div class="meta">
			<span class="m-meta"
				><span class="m-icon m-icon--sm" aria-hidden="true">history</span>Edited
				<time datetime={entry.updatedAt}>{prefs.dateLabel(entry.updatedAt)}</time></span
			>
			<span class="m-meta"
				><span class="m-icon m-icon--sm" aria-hidden="true">public</span>Anyone</span
			>
			<span class="room"></span>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				aria-expanded={panel === 'share'}
				onclick={() => {
					panel = panel === 'share' ? undefined : 'share';
					copied = undefined;
				}}><span class="m-icon" aria-hidden="true">link</span>Share</button
			>
			{#if lore.history.length}
				<button
					type="button"
					class="m-button m-button--variant_text m-button--size_sm"
					aria-expanded={panel === 'history'}
					onclick={() => (panel = panel === 'history' ? undefined : 'history')}
					><span class="m-icon" aria-hidden="true">history</span>History</button
				>
			{/if}
			{#if actor && canEdit && !older && lore.pages.length < pageLimit}
				<a
					class="m-button m-button--variant_text m-button--size_sm"
					href={resolve(
						`/w/[world]/lore?new&parent=${encodeURIComponent(entry.page)}#article`,
						params
					)}><span class="m-icon" aria-hidden="true">add</span>New subpage</a
				>
			{/if}
			{#if actor && !checking && (canEdit || (!older && !entry.stub))}
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--size_sm"
					onclick={() => edit(true)}
				>
					<span class="m-icon" aria-hidden="true">edit</span>{canEdit
						? older
							? 'Restore revision'
							: 'Edit page'
						: 'Suggest an edit'}
				</button>
			{/if}
		</div>
		{#if panel === 'share'}
			<div class="share">
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--size_sm"
					disabled={copying || !pageLink}
					onclick={() => copy(pageLink)}>Copy page link</button
				>
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--size_sm"
					disabled={copying || !revisionLink}
					onclick={() => copy(revisionLink)}>Copy revision link</button
				>
				{#if copied && (copied.path === pageLink || copied.path === revisionLink)}
					<span role="status"
						>{copied.manual
							? 'Copy manually:'
							: copied.path === revisionLink
								? 'Revision link copied.'
								: 'Page link copied.'}</span
					>
					{#if copied.manual}<label class="m-input__root"
							><input
								class="m-input__control"
								aria-label="Copy this link"
								readonly
								value={copied.manual}
								onfocus={(e) => e.currentTarget.select()}
							/></label
						>{/if}
				{/if}
			</div>
		{:else if panel === 'history'}
			<ol class="versions" aria-label="History">
				{#each lore.history as version (version.cid)}
					<li>
						<a
							aria-current={version.cid === entry.cid ? 'page' : undefined}
							href={resolve(
								`/w/[world]/lore?page=${encodeURIComponent(entry.page)}&version=${encodeURIComponent(version.cid)}#article`,
								params
							)}
						>
							<time datetime={version.updatedAt} title={version.updatedAt}
								>{prefs.dateLabel(version.updatedAt)}</time
							>
							· <bdi>{version.title}</bdi>
							{version.cid === latest?.cid ? '(latest)' : ''}
						</a>
					</li>
				{/each}
			</ol>
		{/if}
		{#if older || pinned}<p class="past">
				{older ? 'Earlier revision.' : 'Pinned revision.'}
				<a href={resolve(`/w/[world]/lore?page=${encodeURIComponent(entry.page)}#article`, params)}
					>Read latest</a
				>
			</p>{/if}
		{#if entry.stub}
			<div class="stub">
				<p>Nobody has written this page yet.</p>
				{#if actor && !checking && !canEdit && !older}
					<button
						class="m-button m-button--variant_tonal m-button--size_sm"
						type="button"
						onclick={() => edit(true)}
						><span class="m-icon" aria-hidden="true">edit</span>Suggest a first draft</button
					>
				{/if}
			</div>
		{:else}
			{#key entry.cid}
				<Article {blocks} sectionLink={(id) => link(entry.cid, id)} />
			{/key}
		{/if}
		{@render links(
			older ? 'Current subpages' : 'Subpages',
			lore.pages.filter((p) => p.parent === entry.page)
		)}
		{@render links(
			'Related pages',
			lore.pages.filter((p) => entry.links.includes(p.page))
		)}
		{@render links(
			older ? 'Currently mentioned in' : 'Mentioned in',
			lore.pages.filter((p) => p.links.includes(entry.page))
		)}
	{:else}
		<h1>Lore</h1>
		<p>{lore.pages.length ? 'No matching pages.' : 'No lore pages yet.'}</p>
	{/if}
</article>

{#if !editing && !create && entry && (entry.info.length || headings.length)}
	<aside aria-label="About this page">
		{#if entry.info.length}
			<div class="m-ornamented m-pad facts">
				<dl class="m-datalist__root m-datalist__root--variant_stacked">
					{#each entry.info as fact, i (i)}
						<div class="m-datalist__item m-datalist__item--variant_stacked">
							<dt class="m-datalist__label m-datalist__label--variant_stacked" dir="auto">
								{fact.label}
							</dt>
							<dd class="m-datalist__value m-datalist__value--variant_stacked" dir="auto">
								{fact.value}
							</dd>
						</div>
					{/each}
				</dl>
			</div>
		{/if}
		{#if headings.length}
			<nav class="toc" aria-label="On this page">
				<h2><span class="m-icon m-icon--sm" aria-hidden="true">toc</span>On this page</h2>
				{#each headings as heading (heading.id)}<a
						class:subheading={heading.level === 3}
						href={`#${heading.id}`}><bdi>{heading.text}</bdi></a
					>{/each}
			</nav>
		{/if}
	</aside>
{/if}

<style>
	article,
	aside,
	.links,
	.toc,
	.stub {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}
	article {
		flex: 999 1 480px;
		gap: 14px;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 10px);
	}
	aside {
		flex: 1 1 220px;
		gap: 20px;
		max-width: 100%;
	}
	@media (min-width: 1050px) {
		aside {
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
			max-height: calc(100dvh - var(--chrome-offset, 72px) - 24px);
			overflow: auto;
		}
	}
	h1 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(38px * var(--display-adjust, 1));
		line-height: 1.1;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		text-wrap: balance;
	}
	h2 {
		margin: 0;
		display: flex;
		gap: 6px;
		align-items: center;
		font: 600 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.meta,
	.share,
	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}
	.meta {
		gap: 8px 16px;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.m-meta {
		white-space: normal;
	}
	.room {
		flex: 1;
	}
	.stub {
		align-items: flex-start;
		gap: 12px;
		padding: 24px;
		border: 1px dashed var(--line-strong);
		border-radius: var(--radius-lg);
		font: 400 16px/1.6 var(--font-reading);
	}
	.links,
	.toc {
		gap: 6px;
	}
	.links {
		margin-top: 16px;
		padding-top: 16px;
		border-top: 1px solid var(--line);
	}
	.m-chip {
		height: auto;
		max-width: 100%;
		white-space: normal;
		text-decoration: none;
	}
	.facts {
		background-color: var(--surface-raised);
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		corner-shape: var(--frame-shape, var(--corner-shape));
	}
	.toc a {
		font: 400 14px/20px var(--font-ui);
		text-decoration: none;
		color: var(--ink-muted);
	}
	.toc a:hover {
		color: var(--ink);
	}
	.subheading {
		padding-inline-start: 16px;
	}
	.share,
	.versions,
	.past {
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
		padding: 12px;
		font: 400 14px/20px var(--font-ui);
	}
	.share label {
		flex-basis: 100%;
		min-width: 0;
	}
	.versions {
		max-height: 45dvh;
		overflow: auto;
	}
	.versions a {
		display: block;
		padding: 6px;
	}
	.versions [aria-current] {
		font-weight: 600;
	}
</style>
