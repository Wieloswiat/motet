<script lang="ts">
	import type { Snippet } from 'svelte';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
	import { world } from '#lib/motet/world.js';
	import SheetBody from './SheetBody.svelte';

	let {
		card,
		player,
		author,
		actor,
		own = false,
		children
	}: {
		card: list.Card;
		player: string;
		author: string;
		actor?: string;
		own?: boolean;
		children: Snippet;
	} = $props();

	const pageRef = { world: 'motet' };
</script>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{#if own}
			<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/characters')}>
				<span class="m-icon" aria-hidden="true">arrow_back</span> Characters
			</a>
		{/if}
		{#key card.uri}
			<SheetBody {card} {player} {author} {actor} {children} />
		{/key}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: 24px;
		max-width: 1140px;
	}
	a {
		margin-bottom: 16px;
	}
</style>
