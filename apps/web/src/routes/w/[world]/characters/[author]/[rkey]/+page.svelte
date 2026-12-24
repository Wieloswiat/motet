<script lang="ts">
	import { resolve } from '$app/paths';
	import WorldNav from '../../../WorldNav.svelte';
	import { ownerSheet } from '../../../../../characters/context.js';
	import SheetBody from '../../../../../characters/SheetBody.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const entry = $derived(data.entry);
	const world = $derived(encodeURIComponent(data.world.did));

	const target = $derived({
		world,
		author: encodeURIComponent(entry.author),
		rkey: entry.card.rkey
	});
</script>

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
				{#if data.session?.did === entry.author}
					<a
						class="m-button m-button--variant_tonal"
						href={ownerSheet(entry.author, entry.card.rkey, { world: data.world.did })}
					>
						<span class="m-icon" aria-hidden="true">edit</span>Manage card
					</a>
				{/if}
				{#snippet scenes()}
					<div class="scenes">
						{#each data.scenes as scene (scene.scene)}
							{@const location = data.world.config?.locations?.find(
								(item) => item.id === scene.location
							)}
							<a
								class="m-scene-row__root m-scene-row__root--unread_false scene"
								href={resolve(
									`/w/[world]/play/[scene]?from=${scene.place.epoch}:${scene.place.seq}`,
									{ world, scene: encodeURIComponent(scene.scene) }
								)}
							>
								<span class="m-scene-row__marker" aria-hidden="true"></span>
								<span class="m-scene-row__main">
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
								</span>
								<span class="m-meta"
									><span class="m-icon m-icon--sm" aria-hidden="true">forum</span>{scene.posts}
									{scene.posts === 1 ? 'post' : 'posts'}</span
								>
								<time datetime={scene.lastAt}>{scene.lastAt.slice(0, 10)}</time>
							</a>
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
