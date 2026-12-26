<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import type { Place } from './reading.js';
	import type { SceneView } from './records.js';
	import { savedScenes } from './scene-list.js';

	let {
		world,
		actor,
		scenes,
		config,
		places,
		labels
	}: {
		world: string;
		actor?: string;
		scenes: (SceneView | null)[];
		config?: defs.Config;
		places?: ReadonlyMap<string, Place>;
		labels?: ReadonlyMap<string, string>;
	} = $props();

	const id = $props.id();
	const worldParam = $derived(encodeURIComponent(world));
	let mounted = $state(false);
	const bookmarks = $derived(places ?? (mounted ? savedScenes(world, actor) : undefined));

	onMount(() => {
		mounted = true;
	});
</script>

<!-- Following a scene can ask its tenor for the player's controls. Don't do that on hover. -->
<ul class="scene-list" aria-label="Scenes" data-sveltekit-preload-data="false">
	{#each scenes as scene, index (scene?.key ?? index)}
		<li>
			{#if scene}
				{@const saved = bookmarks?.get(scene.key)}
				{@const target = { world: worldParam, scene: encodeURIComponent(scene.key) }}
				{@const location = config?.locations?.find((item) => item.id === scene.location)}
				{@const arc = config?.arcs?.find((item) => item.id === scene.arc)}
				{@const mine = actor && scene.cast.includes(actor)}
				<a
					class="m-scene-row__root scene-row"
					aria-labelledby="{id}-title-{index} {id}-state-{index}"
					aria-describedby="{id}-meta-{index}"
					href={saved
						? resolve(`/w/[world]/play/[scene]?from=${saved.epoch}:${saved.seq}`, target)
						: resolve('/w/[world]/play/[scene]', target)}
				>
					<span class="m-scene-row__marker" class:saved={!!saved} aria-hidden="true"></span>
					<span class="m-scene-row__main">
						<span id="{id}-title-{index}">
							<span class="m-scene-row__title" dir="auto">{scene.title}</span>
							{#if saved}
								<span class="m-meta resume"
									><span class="m-icon" aria-hidden="true">bookmark</span>Resume at place {saved.seq +
										1} on this device</span
								>
							{/if}
						</span>
						<span class="m-scene-row__where" id="{id}-meta-{index}">
							{#if location}
								<span class="m-meta"
									><span class="m-icon" aria-hidden="true">location_on</span><bdi
										>{location.name}</bdi
									></span
								>
							{/if}
							{#if arc}
								<span class="m-meta"
									><span class="m-icon" aria-hidden="true">auto_stories</span><bdi>{arc.name}</bdi
									>{arc.archived ? ' (archived)' : ''}</span
								>
							{/if}
							<span class="m-meta"
								><span class="m-icon" aria-hidden="true">group</span>Cast · {scene.cast.length}{mine
									? ' · You’re in the cast'
									: ''}</span
							>
							{#if scene.characters?.length}
								{@const assigned = mine
									? scene.characters.filter((role) => role.author === actor).length
									: 0}
								<span class="m-meta"
									><span class="m-icon" aria-hidden="true">theater_comedy</span>{scene.characters
										.length}
									{scene.characters.length === 1 ? 'character' : 'characters'}{#if assigned}
										· {assigned} assigned to you{/if}</span
								>
							{/if}
						</span>
					</span>
					<span class="m-scene-row__state" id="{id}-state-{index}">
						<span class="m-flag" class:m-flag--kind_done={scene.state === 'open'}
							>{scene.state}</span
						>
					</span>
					{#if labels?.size}
						<span class="m-scene-row__cast" aria-hidden="true">
							{#each scene.cast.slice(0, 3) as member, i (i)}
								{@const handle = labels?.get(member)}
								{#if handle}
									<span class="m-avatar m-avatar--kind_account m-avatar--size_xs" title="@{handle}"
										>{handle[0]?.toUpperCase()}</span
									>
								{/if}
							{/each}
						</span>
					{/if}
				</a>
			{:else}
				<div class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline">
					<span class="m-icon m-alert__icon" aria-hidden="true">warning</span>
					<div class="m-alert__content">
						<div class="m-alert__description">A scene record is invalid.</div>
					</div>
				</div>
			{/if}
		</li>
	{/each}
</ul>

<style>
	.scene-list {
		list-style: none;
		margin: 0;
		padding: 0;
		container-type: inline-size;
	}
	.scene-row {
		grid-template-columns: 3px minmax(0, 1fr) fit-content(26%);
		grid-template-areas: 'marker main state';
		overflow-wrap: anywhere;
	}
	@container (min-width: 641px) {
		.scene-row:has(.m-scene-row__cast) {
			grid-template-columns: 3px minmax(0, 1fr) fit-content(26%) 64px;
			grid-template-areas: 'marker main state cast';
		}
	}
	.m-flag,
	.m-meta {
		white-space: normal;
	}
	.saved {
		background-color: var(--accent);
	}
	.resume {
		color: var(--accent-ink);
		font: 13px/18px var(--font-ui);
	}
</style>
