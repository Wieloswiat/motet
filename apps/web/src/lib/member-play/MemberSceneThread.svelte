<script lang="ts">
	import { untrack } from 'svelte';
	import type { Lane } from '@motet/design/engine';
	import { playerDid, playerLabels } from '#lib/components/players.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import ReportDialog from '#lib/moderation/ReportDialog.svelte';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import LaneFilter from './LaneFilter.svelte';
	import { laterThan, type MemberPlace, type MemberScenePage, type Place } from './page.js';
	import PrivateFind from './PrivateFind.svelte';
	import { privatePostText } from './prose/format.js';
	import ThreadPost from './thread/ThreadPost.svelte';

	let {
		actor,
		scene,
		selection,
		laterPage,
		busy,
		bookmark,
		onback,
		onpage,
		onprevious,
		onrefresh,
		onmark,
		onquote
	}: {
		actor: string;
		scene: MemberScenePage;
		selection?: string;
		laterPage: boolean;
		busy: boolean;
		bookmark?: Place;
		onback: () => void;
		onpage: (after?: Place) => Promise<void>;
		onprevious?: () => void;
		onrefresh?: () => void;
		onmark?: (place: Place) => void;
		onquote?: (text: string) => void;
	} = $props();

	const prefs = localPreferences();
	const speakers = $derived([...(scene.memberRoles ?? []), ...(scene.memberHistory ?? [])]);

	// Never use a new account to look up authors or display an already-open page.
	const viewer = untrack(() => actor);
	const active = $derived(viewer === actor && playerDid(actor));
	let lane = $state<Lane>('both');
	let focus = $state(false);
	let marker = $state<HTMLParagraphElement>();

	const visible = $derived(
		lane === 'both'
			? scene.places
			: scene.places.filter(
					(entry) =>
						entry.kind === 'post' &&
						entry.register === (lane === 'ic' ? 'in-character' : 'out-of-character')
				)
	);

	const unread = $derived(visible.findIndex(({ place }) => bookmark && laterThan(place, bookmark)));
	const last = $derived(scene.places.at(-1)?.place);

	const quote = $derived(
		selection && !busy && !scene.archived && !scene.closed ? onquote : undefined
	);

	// A page or account change invalidates both the safety check and bylines immediately.
	const scope = $derived({ actor, scene, selection });
	let resolved = $state.raw<{ scope: typeof scope; labels: Map<string, string> }>();
	const handles = $derived(resolved?.scope === scope ? resolved.labels : undefined);

	function present(entry: MemberPlace, filters: Filters) {
		if (entry.kind !== 'post') return;
		const handle = handles?.get(entry.author);
		const player = handle ? `@${handle}` : `Player …${entry.author.slice(-6)}`;

		const role = speakers.find(
			(speaker) => speaker.id === entry.memberCharacter && speaker.author === entry.author
		)?.name;

		const character =
			entry.npcName &&
			entry.npcAuthor &&
			visibility(filters, { author: entry.npcAuthor, text: entry.npcName }) === 'show'
				? entry.npcName
				: role;

		const item = {
			author: entry.author,
			text: filters.words.length
				? `${character ?? ''} ${player} ${entry.author} ${privatePostText(entry.body)}`
				: ''
		};

		// A one-time reveal grants neither quoting nor finding. Keep DIDs and raw
		// formatting in the safety check, not in the searchable byline and prose.
		const unmuted = visibility(filters, item) === 'show';
		const find = unmuted ? { character, handle: handle && player, body: entry.body } : undefined;

		return { entry, player, character: unmuted ? character : role, item, unmuted, find };
	}

	$effect(() => {
		resolved = undefined;

		if (!active) return;
		const request = new AbortController();
		const page = scope;

		const authors = page.scene.places.flatMap((entry) =>
			entry.kind === 'post' ? [entry.author] : []
		);

		void playerLabels(page.actor, authors, request.signal).then((labels) => {
			if (!request.signal.aborted) resolved = { scope: page, labels };
		});

		return () => request.abort();
	});
</script>

{#snippet posts(filters: Filters)}
	{@const rows = visible.map((entry) => ({ place: entry.place, row: present(entry, filters) }))}
	{#key lane}
		<PrivateFind
			posts={rows.map(({ row }) => row?.find)}
			enabled={!!selection && !!handles && !busy}
		>
			{#snippet children(match)}
				{#each rows as { place, row }, index (`${place.epoch}:${place.seq}`)}
					{#if index === unread}
						<p class="unread" tabindex="-1" bind:this={marker}>Unread</p>
					{:else if index}
						<div class="m-divider__root" role="separator">
							<span class="m-divider__line"></span><span class="m-divider__motif"></span><span
								class="m-divider__line"
							></span>
						</div>
					{/if}
					{#if row}
						{@const { entry, player, character, item, unmuted } = row}
						<SafePost {...item}>
							{@render match(index)}
							<ThreadPost
								{entry}
								{character}
								{player}
								{focus}
								{unmuted}
								onquote={unmuted ? quote : undefined}
								date={entry.createdAt && prefs.dateLabel(entry.createdAt)}
							>
								{#if unmuted && selection && !busy}
									<ReportDialog {actor} subject={entry.author} privateRevision={filters.revision} />
								{/if}
							</ThreadPost>
						</SafePost>
					{:else}
						<p class="m-field__help">Post unavailable.</p>
					{/if}
				{:else}
					<p class="m-field__help">No posts in this lane on this page.</p>
				{/each}
			{/snippet}
		</PrivateFind>
	{/key}
	{#if onmark && last && lane === 'both' && (!bookmark || unread >= 0)}
		{@const through = last}
		<button
			type="button"
			class="m-button m-button--variant_text mark"
			onclick={() => onmark?.(through)}
			disabled={busy}
		>
			<span class="m-icon" aria-hidden="true">done_all</span>Mark as read through place {through.seq +
				1}{through.epoch ? ` · epoch ${through.epoch}` : ''}
		</button>
	{/if}
{/snippet}

<nav aria-label="Scene navigation">
	<button class="m-button m-button--variant_text" type="button" onclick={onback} disabled={busy}
		><span class="m-icon" aria-hidden="true">arrow_back</span>Back to scenes</button
	>
</nav>
{#if !active}
	<p role="alert">Reload to check your account.</p>
{:else}
	<header class="m-world__sceneHeader">
		<h1 class="m-world__sceneTitle m-flanked" tabindex="-1" data-member-heading dir="auto">
			{scene.title}
		</h1>
		<div class="m-world__sceneFields">
			<span class="m-meta"
				><span class="m-icon m-icon--sm" aria-hidden="true">lock</span>Members only{scene.archived
					? ' · World archived · read only'
					: scene.closed
						? ' · Scene closed'
						: ''}</span
			>
			{#if scene.places.length}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					aria-pressed={focus}
					onclick={() => (focus = !focus)}>{focus ? 'Exit focus' : 'Focus'}</button
				>
				<LaneFilter bind:lane />
			{/if}
		</div>
		<div class="reading-tools">
			{#if laterPage}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => onpage()}
					disabled={busy}>First page</button
				>
			{/if}
			{#if marker && unread > 0}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => marker?.focus()}>Jump to unread</button
				>
			{/if}
		</div>
	</header>
	<div class="m-world__stream">
		<section aria-labelledby="member-posts">
			<h2 class="m-visually-hidden" id="member-posts">Admitted posts</h2>
			{#if !scene.places.length}
				<p class="m-field__help">
					{laterPage ? 'No posts on this page.' : 'No posts have been admitted yet.'}
				</p>
			{:else}
				<SafetyReader {actor} page={scope} items={scene.places}>
					{#snippet children(checked, filters)}
						{#if filters?.words.length && !handles}
							<p aria-live="polite">Checking bylines…</p>
						{:else if checked && filters}
							{@render posts(filters)}
						{/if}
					{/snippet}
				</SafetyReader>
			{/if}
			{#if (onprevious && laterPage) || scene.next || onrefresh}
				<nav class="pages" aria-label="Scene pages">
					{#if onprevious && laterPage}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={onprevious}
							disabled={busy}>Previous page</button
						>
					{/if}
					{#if scene.next}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={() => onpage(scene.next)}
							disabled={busy}>Next page</button
						>
					{:else if onrefresh}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={onrefresh}
							disabled={busy}><span class="m-icon" aria-hidden="true">refresh</span>Refresh</button
						>
					{/if}
				</nav>
			{/if}
		</section>
	</div>
{/if}

<style>
	.m-world__sceneHeader,
	.m-world__stream {
		width: 100%;
		min-width: 0;
	}
	.m-world__sceneHeader {
		border-bottom: 1px solid var(--line);
		padding-top: 0;
	}
	h1 {
		overflow-wrap: anywhere;
	}
	.m-world__sceneFields {
		gap: 8px;
	}
	:global(:is([data-post='card'], [data-post='dossier'], [data-post='log'])) .m-divider__root {
		display: none;
	}
	.unread {
		display: flex;
		align-items: center;
		gap: 12px;
		font: var(--text-ui-label);
		color: var(--accent-ink);
		margin-block: 8px;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	.unread::before,
	.unread::after {
		content: '';
		flex: 1;
		height: 1px;
		background: var(--accent);
	}
	.reading-tools,
	.pages {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.pages {
		justify-content: center;
	}
	.pages,
	.mark {
		margin-top: 12px;
	}
	.mark {
		white-space: normal;
		height: auto;
		min-height: var(--control-h);
	}
</style>
