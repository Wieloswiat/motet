<script lang="ts">
	import { resolve } from '$app/paths';
	import CharacterSheet from '../CharacterSheet.svelte';
	import CardActions from './CardActions.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const world = $derived(encodeURIComponent(data.context?.world ?? ''));
</script>

<CharacterSheet>
	<nav aria-label="Characters">
		{#if data.context}
			<a
				class="m-button m-button--variant_text m-button--size_sm"
				href={resolve('/w/[world]/characters?show=mine', { world })}
			>
				<span class="m-icon" aria-hidden="true">arrow_back</span>World characters
			</a>
		{/if}
		<a
			class="m-button m-button--variant_text m-button--size_sm"
			href={resolve(`/characters?world=${world}#published`)}
		>
			All your cards
		</a>
		{#if data.context?.scene}
			<a
				class="m-button m-button--variant_filled"
				href={resolve(
					`/w/[world]/play/[scene]?character=${encodeURIComponent(data.card.uri)}#compose-heading`,
					{ world, scene: encodeURIComponent(data.context.scene) }
				)}
			>
				<span class="m-icon" aria-hidden="true">ink_pen</span>Write as <bdi>{data.card.name}</bdi>
			</a>
		{:else if data.context}
			<a class="m-button m-button--variant_tonal" href={resolve('/w/[world]/play', { world })}
				>Browse scenes</a
			>
		{/if}
	</nav>
	{#if data.context}
		<p>
			Choose this card when writing in a public scene. It appears in that World’s directory after
			the scene accepts your post.
		</p>
	{/if}
	{#key `${data.card.uri}#${data.card.cid}`}
		<CardActions card={data.card} player={data.player} context={data.context} />
	{/key}
</CharacterSheet>

<style>
	nav {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
		margin-bottom: 16px;
	}
	.m-button {
		white-space: normal;
		max-width: 100%;
		overflow-wrap: anywhere;
	}
	p {
		margin: 0 0 24px;
		color: var(--ink-muted);
	}
</style>
