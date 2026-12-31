<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, getAbortSignal, onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import { at_motet_pilot_listscenes as list } from '@motet/lexicons';
	import { publicMember } from '../../../../../characters/listing.js';
	import WorldListing from '../../WorldListing.svelte';
	import { query, XrpcError } from '#lib/api.js';
	import ReviewDesk from '#lib/character-review/ReviewDesk.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import type { Filters } from '#lib/moderation/api.js';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { visibility } from '#lib/moderation/reading.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { decodeScene } from '../../../play/records.js';
	import WorldNav from '../../../WorldNav.svelte';
	import { ownerSheet } from '../../../../../characters/context.js';
	import { entryText } from '../../../../../characters/safety.js';
	import SheetBody from '../../../../../characters/SheetBody.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const entry = $derived(data.entry);
	const world = $derived(encodeURIComponent(data.world.did));

	const actor = $derived(data.session?.did);
	const mine = $derived(actor === entry.author);
	let active = $state(false);
	const canSuggest = $derived(active && mine && !data.world.config?.archived);

	onMount(() => {
		active = !document.hidden;
		const hide = () => (active = false);
		const leave = onAccountLeave(hide);
		window.addEventListener('motet:changing-account', hide);

		const unsubscribe = subscribeAccounts(([current]) => {
			active = !document.hidden && current?.did === data.session?.did;
		});

		return () => {
			unsubscribe();
			window.removeEventListener('motet:changing-account', hide);
			leave();
		};
	});

	const target = $derived({
		world,
		author: encodeURIComponent(entry.author),
		rkey: entry.card.rkey
	});

	type Assignment = { key: string; title: string; record: unknown };

	type CastPage = { assigned: Assignment[]; free: SvelteSet<string>; next?: string };

	let castCursor = $state<string>();
	let cast = $state.raw<CastPage>();
	let notice = $state<'renew' | 'archived' | 'unavailable'>();

	function compose(scene: string) {
		return resolve(
			`/w/[world]/play/[scene]?character=${encodeURIComponent(entry.card.uri)}#compose-heading`,
			{ world, scene: encodeURIComponent(scene) }
		);
	}

	let scenesPage = $state.raw<PageProps['data']>();

	// Recheck on each visit to Scenes. A safety refresh hides the sheet briefly
	// but doesn't end that visit or grant a different player access.
	function selectScenes(open: boolean) {
		if (!open || scenesPage !== data) castCursor = undefined;
		scenesPage = open ? data : undefined;
	}

	$effect(checkCast);

	// An appearance can outlive a cast change. The cast itself can outlive membership.
	function checkCast() {
		cast = undefined;
		notice = undefined;

		if (!canSuggest || scenesPage !== data) return;
		const checking = getAbortSignal();
		const signal = AbortSignal.any([checking, AbortSignal.timeout(35_000)]);
		const cursor = castCursor;
		const appearances = new SvelteSet(data.scenes.map(({ scene }) => scene));
		const did = data.world.did;
		const author = entry.author;
		const uri = entry.card.uri;
		void query<list.ListScenesOutput>(
			(input, init) => fetch(input, { ...init, signal }),
			list.ListScenesNsid,
			{ actor: did, limit: 100, cursor }
		)
			.then(async ({ scenes, cursor: next }) => {
				if (signal.aborted) return;
				const assigned: Assignment[] = [];
				const free = new SvelteSet<string>();

				for (const record of scenes) {
					const scene = decodeScene(record, did);

					if (scene?.state !== 'open' || !scene.cast.includes(author)) continue;
					const roles = scene.characters?.filter((role) => role.author === author);

					if (!roles?.length && appearances.has(scene.key)) free.add(scene.key);
					else if (roles?.some((role) => role.uri === uri))
						assigned.push({ key: scene.key, title: scene.title, record: record.value });
				}

				// Check once for this page, only if there’s a possible shortcut. Never keep a roster.
				if (assigned.length || free.size) {
					const status = await publicMember(author, did, signal);

					if (signal.aborted) return;

					if (status === 'archived') notice = 'archived';

					if (status !== 'member' && status !== 'owner') return;
				}

				cast = { assigned, free, next: next === cursor ? undefined : next };
			})
			.catch((cause) => {
				if (checking.aborted) return;
				notice =
					cause instanceof XrpcError && cause.error === 'OAuthSessionRequired'
						? 'renew'
						: 'unavailable';
			});
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(() => (active = false));
	}}
/>

{#snippet inCast({ assigned, next }: CastPage, filters: Filters | null | undefined)}
	{@const visible = assigned.filter(
		({ title, record }) =>
			visibility(filters, { author: data.world.did, text: title, record }) === 'show'
	)}
	{#if visible.length || next || castCursor}
		<section aria-labelledby="cast-heading">
			<h2 id="cast-heading">In the cast</h2>
			{#each visible as scene (scene.key)}
				<a
					class="m-scene-row__root assigned"
					href={compose(scene.key)}
					aria-label="Write as {entry.card.name} in {scene.title}"
				>
					<span class="m-scene-row__marker" aria-hidden="true"></span>
					<span class="m-scene-row__title" dir="auto">{scene.title}</span>
					<span class="m-button m-button--variant_tonal m-button--size_sm write">
						<span class="m-icon" aria-hidden="true">ink_pen</span>Write as
						<bdi>{entry.card.name}</bdi>
					</span>
				</a>
			{:else}
				<p>No visible assignments on this page.</p>
			{/each}
			{#if castCursor}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => (castCursor = undefined)}>First cast page</button
				>
			{/if}
			{#if next}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => (castCursor = next)}>Next cast page</button
				>
			{/if}
		</section>
		{#if data.scenes.length}<h2>Public appearances</h2>{/if}
	{/if}
{/snippet}

{#snippet sheet(filters: Filters | null | undefined)}
	<SafePost author={entry.author} text={filters?.words.length ? entryText(entry) : ''}>
		<SheetBody
			{entry}
			card={entry.card}
			player={entry.handle ? `@${entry.handle}` : entry.author}
			author={entry.author}
			{actor}
			onScenes={selectScenes}
			showScenes={scenesPage === data ||
				data.paged ||
				(mine && !entry.posts && !data.world.config?.archived)}
		>
			{#if mine}
				<a
					class="m-button m-button--variant_tonal"
					data-sveltekit-preload-data="false"
					href={ownerSheet(entry.author, entry.card.rkey, { world: data.world.did })}
				>
					<span class="m-icon" aria-hidden="true">edit</span>Manage card
				</a>
			{/if}
			{#if entry.listingCid && data.session}
				{#key `${data.session.did}/${entry.listingCid}`}
					<WorldListing {entry} actor={data.session.did} world={data.world.did} />
				{/key}
			{/if}
			{#snippet scenes()}
				{@const appearances = data.scenes.filter(
					({ title }) => visibility(filters, { author: data.world.did, text: title }) === 'show'
				)}
				<div class="scenes" data-sveltekit-preload-data="false">
					{#if canSuggest && cast}
						{@render inCast(cast, filters)}
					{:else if canSuggest && notice === 'renew'}
						<p>Update permissions to check your place in the cast.</p>
						<RenewSession actor={entry.author} />
					{:else if canSuggest && notice}
						<p role="status">
							{notice === 'archived'
								? 'This World is archived.'
								: 'Couldn’t check your place in the cast.'}
						</p>
					{/if}
					{#each appearances as scene (scene.scene)}
						{@const location = data.world.config?.locations?.find(
							(item) => item.id === scene.location
						)}
						{@const route = { world, scene: encodeURIComponent(scene.scene) }}
						<div class="m-scene-row__root m-scene-row__root--unread_false scene">
							<span class="m-scene-row__marker" aria-hidden="true"></span>
							<a
								class="m-scene-row__main"
								href={resolve(
									`/w/[world]/play/[scene]?from=${scene.place.epoch}:${scene.place.seq}`,
									route
								)}
							>
								<span class="m-scene-row__title" dir="auto">{scene.title}</span>
								{#if location && visibility(filters, { text: location.name }) === 'show'}
									<span class="m-scene-row__where"
										><span class="m-meta"
											><span class="m-icon m-icon--sm" aria-hidden="true">location_on</span><bdi
												>{location.name}</bdi
											></span
										></span
									>
								{/if}
							</a>
							<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">forum</span>{scene.posts}
								{scene.posts === 1 ? 'post' : 'posts'}</span
							>
							<time datetime={scene.lastAt}>{scene.lastAt.slice(0, 10)}</time>
							{#if canSuggest && cast?.free.has(scene.scene)}
								<a
									class="m-button m-button--variant_tonal m-button--size_sm write"
									href={compose(scene.scene)}
								>
									<span class="m-icon" aria-hidden="true">ink_pen</span>Write as
									<bdi>{entry.card.name}</bdi><span class="m-visually-hidden">
										in {scene.title}</span
									>
								</a>
							{/if}
						</div>
					{:else}
						<p>
							{data.scenes.length
								? 'Scenes on this page are hidden by your safety settings.'
								: data.paged
									? 'No more scenes.'
									: 'No public appearances yet.'}
						</p>
						{#if canSuggest && !data.paged}
							<a href={resolve('/w/[world]/play?status=yours', { world })}>Browse your scenes</a>
						{/if}
					{/each}
					{#if data.paged}
						<a
							class="m-button m-button--variant_text"
							href={resolve('/w/[world]/characters/[author]/[rkey]?cursor=0', target)}
							>Latest scenes</a
						>
					{/if}
					{#if data.cursor}
						<a
							class="m-button m-button--variant_outline"
							href={resolve(
								`/w/[world]/characters/[author]/[rkey]?cursor=${encodeURIComponent(data.cursor)}`,
								target
							)}>More scenes</a
						>
					{/if}
				</div>
			{/snippet}
		</SheetBody>
		{#if actor && mine && entry.listingCid}
			{#key entry.card.cid}
				<ReviewDesk
					{actor}
					world={data.world.did}
					members={false}
					card={{ author: actor, id: entry.card.rkey, cid: entry.card.cid }}
				/>
			{/key}
		{/if}
	</SafePost>
	{#if active && actor && !mine && entry.listingCid && filters?.blocked.includes(entry.author)}
		{#key entry.listingCid}
			<WorldListing
				{actor}
				world={data.world.did}
				entry={{
					author: entry.author,
					listingCid: entry.listingCid,
					card: { rkey: entry.card.rkey }
				}}
			/>
		{/key}
	{/if}
{/snippet}

<div class="m-world__root">
	<main id="main-content" class="m-world__page" tabindex="-1">
		<WorldNav world={data.world} current="Characters" />
		<a
			class="m-button m-button--variant_text m-button--size_sm back"
			href={resolve('/w/[world]/characters', { world })}
		>
			<span class="m-icon" aria-hidden="true">arrow_back</span>Characters
		</a>
		{#key JSON.stringify([actor, world, entry.card.uri])}
			<SafetyReader {actor} page={entry} items={[entry]} onfailure={() => selectScenes(false)}>
				{#snippet children(checked, filters)}
					{#if checked}{@render sheet(actor ? filters : null)}{/if}
				{/snippet}
			</SafetyReader>
		{/key}
	</main>
</div>

<style>
	main.m-world__page {
		padding-top: 8px;
	}
	.back {
		margin: 24px 0 16px -8px;
	}
	.scenes {
		display: flex;
		flex-direction: column;
	}
	h2 {
		margin: 0 0 8px;
		font: var(--text-ui-title);
	}
	section {
		margin-bottom: 20px;
	}
	.assigned {
		grid-template-columns: 3px minmax(0, 1fr) fit-content(45%);
		grid-template-areas: 'marker title action';
	}
	.assigned .write {
		grid-area: action;
	}
	.scene {
		grid-template-columns: 3px minmax(0, 1fr) auto 11ch;
		row-gap: 6px;
	}
	.m-scene-row__main {
		text-decoration: none;
		color: inherit;
	}
	.m-scene-row__main::after {
		content: '';
		position: absolute;
		inset: 0;
	}
	.write {
		position: relative;
		grid-column: 2 / -1;
		justify-self: start;
		max-width: 100%;
		white-space: normal;
		overflow-wrap: anywhere;
	}
	time {
		color: var(--ink-muted);
		font: var(--text-ui-meta);
	}
	@container (max-width:520px) {
		.assigned {
			grid-template-columns: 3px minmax(0, 1fr);
			grid-template-areas: 'marker title' 'marker action';
			row-gap: 6px;
		}
		.scene {
			grid-template-columns: 3px minmax(0, 1fr) auto;
		}
		time {
			grid-column: 2 / -1;
		}
	}
</style>
