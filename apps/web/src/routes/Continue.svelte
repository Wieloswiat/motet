<script lang="ts">
	import { onMount } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import { resolve } from '$app/paths';
	import { at_motet_pilot_getscene as api } from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import NeedsYou from '#lib/inbox/NeedsYou.svelte';
	import Activity from '#lib/activity/Activity.svelte';
	import MemberActivity from '#lib/activity/MemberActivity.svelte';
	import { readerFilters } from '#lib/moderation/reading.js';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import { validWorldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { StoredPreferences } from '#lib/motet/preferences.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { localRecords } from './settings/local-records.js';
	import { decodePost, decodeScene } from './w/[world]/play/records.js';
	import { cursorBefore, readPlaces, setPlace, type SavedPlace } from './w/[world]/play/reading.js';
	import HomeCard, { sceneRoute } from './HomeCard.svelte';

	interface Destination {
		world: string;
		scene: string;
		place?: SavedPlace;
		draft: boolean;
	}

	let {
		account,
		reader,
		memberPlayEnabled
	}: { account: string; reader?: StoredPreferences; memberPlayEnabled: boolean } = $props();

	const prefs = localPreferences();
	const filters = readerFilters();
	const controller = new AbortController();
	let rows = $state<{ item: Destination; summary: ReturnType<typeof loadScene> }[]>([]);
	let remaining = $state<Destination[]>([]);
	let removeFailed = $state(false);

	async function loadScene({ world, scene, place }: Destination) {
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]);

		try {
			const page = await query<api.GetSceneOutput>(
				(input, init) =>
					fetch(input, {
						...init,
						signal,
						credentials: 'omit',
						cache: 'no-store',
						redirect: 'error'
					}),
				api.GetSceneNsid,
				{ actor: world, scene, cursor: cursorBefore(place), limit: place ? 2 : 1 }
			);

			const decoded = decodeScene(page.scene, world);

			if (decoded?.key !== scene || page.world.did !== world) return null;
			const post = page.posts[0];

			const later =
				place &&
				page.posts.some(
					({ place: p }) => p.epoch > place.epoch || (p.epoch === place.epoch && p.seq > place.seq)
				);

			return {
				title: decoded.title,
				entry: page.world,
				record: page.scene.value,
				later,
				post,
				content: post && decodePost(post)
			};
		} catch {
			return null;
		}
	}

	function more() {
		// Saved places and drafts can point at the same scene. Limit each batch to six public lookups.
		for (const item of remaining.splice(0, 6)) rows.push({ item, summary: loadScene(item) });
	}

	onMount(() => {
		const items = new SvelteMap<string, Destination>();

		for (const place of readPlaces(account))
			items.set(`${place.world}/${place.scene}`, {
				world: place.world,
				scene: place.scene,
				place,
				draft: false
			});

		try {
			for (const {
				destination: { world, scene }
			} of localRecords(account).drafts) {
				const key = `${world}/${scene}`;
				items.set(key, { world, scene, place: items.get(key)?.place, draft: true });
			}
		} catch {
			// A storage policy can prevent enumerating draft keys without affecting the saved places.
		}

		remaining = [...items.values()];
		more();

		return () => controller.abort();
	});

	function remove(item: Destination) {
		const { world, scene, place } = item;
		const saved = readPlaces(account).find((p) => p.world === world && p.scene === scene);
		removeFailed =
			!place ||
			saved?.epoch !== place.epoch ||
			saved.seq !== place.seq ||
			!setPlace(account, world, scene, null);

		if (removeFailed) return;

		if (item.draft) {
			item.place = undefined;
		} else rows = rows.filter((row) => row.item !== item);
	}
</script>

{#snippet indicators(item: Destination, later?: boolean)}
	{#if item.draft}<span class="m-flag m-flag--kind_draft"
			><span class="m-icon m-icon--sm" aria-hidden="true">draft</span>Draft</span
		>{/if}
	{#if item.place}
		<span class="m-flag" class:m-flag--kind_turn={later}>
			<span class="m-icon m-icon--sm" aria-hidden="true"
				>{later ? 'mark_chat_unread' : 'bookmark'}</span
			>
			{later ? 'Later posts' : 'Saved place'}
			<span class="m-visually-hidden"
				>Resume at place {item.place.seq + 1} · epoch {item.place.epoch}</span
			></span
		>
	{/if}
{/snippet}

{#snippet sceneLink(
	item: Destination,
	result: NonNullable<Awaited<ReturnType<typeof loadScene>>>,
	featured: boolean
)}
	{@const { entry, title, content, post, later } = result}
	{@const name = worldLabel(entry)}
	<SafePost author={entry.did} text={`${name} ${title}`} record={result.record}>
		{#if featured}
			<HomeCard {entry} {reader} scene={{ key: item.scene, place: item.place }}>
				<span class="body">
					<span class="from"
						><span class="m-avatar m-avatar--kind_world m-avatar--size_xs" aria-hidden="true"
							>{name.match(/^./u)?.[0].toUpperCase()}</span
						><bdi>{name}</bdi></span
					>
					<span class="title" dir="auto">{title}</span>
					{#if content && post}
						{@const author =
							(content.characterKey && post.characterName) ||
							post.authorName ||
							(validWorldHandle(post.authorHandle) ? `@${post.authorHandle}` : post.author)}
						<SafePost
							preview
							author={post.author}
							text={`${author} ${content.body}`}
							record={post.value}
						>
							<span class="excerpt">
								<span class="m-avatar m-avatar--kind_character m-avatar--size_lg" aria-hidden="true"
									>{author.replace(/^@/, '').match(/^./u)?.[0].toUpperCase()}</span
								>
								<span class="post"
									><bdi class="m-post__name">{author}</bdi><span class="line" dir="auto"
										>{content.body.slice(0, 512)}</span
									></span
								>
							</span>
						</SafePost>
					{/if}
					<span class="foot"
						>{@render indicators(item, later)}<span class="m-button m-button--variant_filled"
							><span class="m-icon" aria-hidden="true">{item.draft ? 'edit' : 'arrow_forward'}</span
							>Continue</span
						></span
					>
				</span>
			</HomeCard>
		{:else}
			<a
				class="m-scene-row__root"
				data-sveltekit-preload-data="false"
				href={resolve(...sceneRoute(item.world, item.scene, item.place))}
			>
				<span
					class="m-scene-row__marker"
					class:m-scene-row__marker--unread_true={later}
					aria-hidden="true"
				></span>
				<span class="m-scene-row__main">
					<bdi class="m-scene-row__title" class:m-scene-row__title--unread_true={later}>{title}</bdi
					>
					<span class="m-scene-row__where"
						><span class="m-meta"
							><span class="m-avatar m-avatar--kind_world m-avatar--size_xs" aria-hidden="true"
								>{name.match(/^./u)?.[0].toUpperCase()}</span
							><bdi>{name}</bdi></span
						></span
					>
				</span>
				<span class="m-scene-row__state">{@render indicators(item, later)}</span>
				{#if content}<time
						class="m-scene-row__time"
						datetime={content.createdAt}
						title={prefs.dateLabel(content.createdAt)}
						>{prefs.dateLabel(content.createdAt).split(' · ')[0]}</time
					>{/if}
			</a>
		{/if}
	</SafePost>
{/snippet}

<div class="play">
	{#if rows.length}
		<section aria-labelledby="continue-heading">
			<h2 class="m-visually-hidden" id="continue-heading">Continue</h2>
			<div class="shelf">
				{#each rows as { item, summary }, i (summary)}
					<div class:featured={i === 0} class="row">
						{#await summary}
							<p>Loading scene…</p>
						{:then result}
							{#if result}
								{@render sceneLink(item, result, i === 0)}
							{:else}<p>Scene unavailable.</p>{/if}
						{/await}
						{#if item.place}
							<button
								class="m-icon-button m-icon-button--variant_standard"
								type="button"
								title="Remove saved place"
								aria-label="Remove saved place"
								onclick={() => remove(item)}
								><span class="m-icon" aria-hidden="true">close</span></button
							>
						{/if}
					</div>
				{/each}
			</div>
			{#if remaining.length}<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={more}>More saved scenes</button
				>{/if}
			{#if removeFailed}<p role="alert">
					Couldn’t remove the saved place. Reload and check it again.
				</p>{/if}
		</section>
	{/if}
	<div class="updates">
		{#if filters()}<NeedsYou actor={account} />{/if}
		{#if memberPlayEnabled}<MemberActivity actor={account} />{/if}
		<Activity actor={account} surface="home" />
	</div>
</div>

<style>
	.play {
		display: flex;
		flex-wrap: wrap;
		gap: 1.5rem 2rem;
		align-items: start;
	}
	.updates {
		display: grid;
		min-width: 0;
		flex: 1 1 19rem;
		gap: 0.75rem;
	}
	.updates:not(:has(> :global(section))),
	.play:not(:has(:global(section))) {
		display: none;
	}
	section {
		flex: 1.45 1 32rem;
		min-width: 0;
		container-type: inline-size;
	}
	.shelf {
		display: grid;
		grid-template-columns: minmax(0, 1.45fr) minmax(0, 1fr);
		column-gap: 32px;
		align-items: start;
		grid-template-rows: repeat(5, auto) 1fr;
	}
	.row {
		display: flex;
		align-items: center;
		min-height: 64px;
		min-width: 0;
		grid-column: 2;
		overflow-wrap: anywhere;
		position: relative;
		container-type: inline-size;
	}
	.featured {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		grid-row: 1/7;
		grid-column: 1;
	}
	.featured button {
		position: absolute;
		inset: 8px 8px auto auto;
		background: var(--surface);
		color: var(--ink);
	}
	.body {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 0 24px 20px;
	}
	.from {
		display: flex;
		align-items: center;
		gap: 8px;
		font: 500 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.title {
		font: var(--display-weight, 600) calc(32px * var(--display-adjust, 1))/1.1 var(--font-display);
		font-variation-settings: var(--display-axes);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
		text-wrap: balance;
	}
	.excerpt {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: 16px;
		margin-top: 14px;
	}
	.post {
		display: grid;
		gap: 4px;
		align-content: start;
	}
	.line {
		display: -webkit-box;
		overflow: hidden;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 3;
		line-clamp: 3;
		font: 400 calc(17px * var(--text-scale, 1))/1.55 var(--font-reading);
		text-wrap: pretty;
	}
	.foot {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 12px;
		align-items: center;
		margin-top: 16px;
	}
	.foot .m-button {
		margin-inline-start: auto;
	}
	.m-scene-row__root {
		flex: 1;
		min-width: 0;
		grid-template-columns: 3px minmax(0, 1fr) auto;
		grid-template-areas: 'marker main time' 'marker state state';
	}
	.m-scene-row__state {
		display: flex;
		justify-content: start;
		flex-wrap: wrap;
	}
	.m-scene-row__time {
		font-size: 13px;
	}
	.m-flag,
	.m-meta {
		white-space: normal;
		height: auto;
	}
	p {
		margin: 0;
		color: var(--ink-muted);
	}
	@container (max-width: 60rem) {
		.shelf {
			display: block;
		}
		.featured {
			margin-bottom: 16px;
		}
	}
	@media (max-width: 760px) {
		.title {
			font-size: calc(26px * var(--display-adjust, 1));
		}
		.body {
			padding: 0 16px 16px;
		}
	}
</style>
