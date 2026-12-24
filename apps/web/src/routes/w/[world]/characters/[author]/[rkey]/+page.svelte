<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, getAbortSignal, onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import {
		at_motet_pilot_listscenes as list,
		at_motet_pilot_membership as membership
	} from '@motet/lexicons';
	import { procedure, query } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { decodeScene } from '../../../play/records.js';
	import WorldNav from '../../../WorldNav.svelte';
	import { ownerSheet } from '../../../../../characters/context.js';
	import SheetBody from '../../../../../characters/SheetBody.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const entry = $derived(data.entry);
	const world = $derived(encodeURIComponent(data.world.did));

	const mine = $derived(data.session?.did === entry.author);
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

	let castScenes = $state.raw<SvelteSet<string>>();

	// An appearance can outlive a cast change. The cast itself can outlive membership.
	function checkCast() {
		castScenes = undefined;

		if (!canSuggest || !data.scenes.length) return;
		const signal = AbortSignal.any([getAbortSignal(), AbortSignal.timeout(35_000)]);
		const appearances = data.scenes;
		const did = data.world.did;
		const actor = entry.author;
		void query<list.ListScenesOutput>(
			(input, init) => fetch(input, { ...init, signal }),
			list.ListScenesNsid,
			{ actor: did, limit: 100 }
		)
			.then(async ({ scenes }) => {
				if (signal.aborted) return;
				const open = new SvelteSet<string>();

				for (const record of scenes) {
					const scene = decodeScene(record, did);

					if (scene?.state === 'open' && scene.cast.includes(actor)) open.add(scene.key);
				}

				// Check once for this page, only if there’s a possible shortcut. Never keep a roster.
				if (!appearances.some(({ scene }) => open.has(scene))) return;

				const { status, membersOnly, archived } = await procedure<
					membership.MembershipInput,
					membership.MembershipOutput
				>(membership.MembershipNsid, { actor, world: did, action: 'status' }, signal, actor);

				if (signal.aborted || membersOnly !== false || archived) return;

				if (status === 'member' || status === 'owner') castScenes = open;
			})
			.catch(() => {
				// The optional shortcut must never hide an admitted post.
			});
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(() => (active = false));
	}}
/>

<div class="m-world__root">
	<main id="main-content" class="m-world__page" tabindex="-1">
		<WorldNav world={data.world} current="Characters" />
		<a
			class="m-button m-button--variant_text m-button--size_sm back"
			href={resolve('/w/[world]/characters', { world })}
		>
			<span class="m-icon" aria-hidden="true">arrow_back</span>Characters
		</a>
		{#key `${world}/${entry.card.uri}`}
			<SheetBody
				{entry}
				card={entry.card}
				player={entry.handle ? `@${entry.handle}` : entry.author}
				author={entry.author}
				actor={data.session?.did}
				showScenes={data.paged}
			>
				{#if mine}
					<a
						class="m-button m-button--variant_tonal"
						data-sveltekit-preload-data="off"
						href={ownerSheet(entry.author, entry.card.rkey, { world: data.world.did })}
					>
						<span class="m-icon" aria-hidden="true">edit</span>Manage card
					</a>
				{/if}
				{#snippet scenes()}
					<div class="scenes" data-sveltekit-preload-data="off" {@attach checkCast}>
						{#each data.scenes as scene (scene.scene)}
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
									{#if location}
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
								{#if canSuggest && castScenes?.has(scene.scene)}
									<a
										class="m-button m-button--variant_tonal m-button--size_sm write"
										href={resolve(
											`/w/[world]/play/[scene]?character=${encodeURIComponent(entry.card.uri)}#compose-heading`,
											route
										)}
									>
										<span class="m-icon" aria-hidden="true">ink_pen</span>Write as
										<bdi>{entry.card.name}</bdi><span class="m-visually-hidden">
											in {scene.title}</span
										>
									</a>
								{/if}
							</div>
						{:else}
							<p>No more scenes.</p>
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
		.scene {
			grid-template-columns: 3px minmax(0, 1fr) auto;
		}
		time {
			grid-column: 2 / -1;
		}
	}
</style>
