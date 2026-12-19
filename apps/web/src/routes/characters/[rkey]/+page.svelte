<script lang="ts">
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
</script>

<svelte:head><title>{data.card.name} · Characters · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/characters')}>
			<span class="m-icon" aria-hidden="true">arrow_back</span> Characters
		</a>
		<article class="m-character__root m-ornamented m-marked">
			<header>
				<h1 class="m-character__name" dir="auto">{data.card.name}</h1>
				<span class="m-character__owner">Played by {data.player}</span>
			</header>
			{#if data.card.summary}
				<p dir="auto">{data.card.summary}</p>
			{/if}
			<footer class="m-character__foot">
				<span class="m-chip m-chip--kind_fact"
					><span class="m-icon" aria-hidden="true">public</span>Public</span
				>
				<time datetime={data.card.createdAt}>{data.card.createdAt.slice(0, 10)}</time>
			</footer>
		</article>
	</main>
</div>

<style>
	main.m-page__main {
		max-width: 760px;
		padding-top: 24px;
	}
	article.m-character__root {
		grid-template-columns: minmax(0, 1fr);
		padding: clamp(20px, 5vw, 40px);
		margin-top: 16px;
		overflow-wrap: anywhere;
	}
	h1.m-character__name {
		font-size: calc(40px * var(--name-adjust, 1));
	}
	p {
		white-space: pre-wrap;
		font: 1.125rem/1.65 var(--font-reading);
	}
	time {
		color: var(--ink-muted);
	}
</style>
