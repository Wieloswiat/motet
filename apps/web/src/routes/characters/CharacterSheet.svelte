<script lang="ts">
	import type { Snippet } from 'svelte';
	import { world } from '#lib/motet/world.js';

	let { children }: { children: Snippet } = $props();
	const pageRef = { world: 'motet' };
</script>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{@render children()}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: 24px;
		max-width: 1140px;
	}
</style>
