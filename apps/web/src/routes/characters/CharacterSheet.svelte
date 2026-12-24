<script lang="ts">
	import type { Snippet } from 'svelte';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
	import { world } from '#lib/motet/world.js';

	let {
		card,
		player,
		own = false,
		children
	}: { card: list.Card; player: string; own?: boolean; children: Snippet } = $props();

	const pageRef = { world: 'motet' };
</script>

<svelte:head><title>{card.name} · Characters · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{#if own}
			<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/characters')}>
				<span class="m-icon" aria-hidden="true">arrow_back</span> Characters
			</a>
		{/if}
		<article class="m-character__root m-ornamented m-marked">
			<header>
				<h1 class="m-character__name" dir="auto">{card.name}</h1>
				<span class="m-character__owner">Played by <bdi>{player}</bdi></span>
			</header>
			<div class="m-character__foot">
				<span class="m-chip m-chip--kind_fact"
					><span class="m-icon" aria-hidden="true">public</span>Public</span
				>
				<time datetime={card.createdAt}>Created {card.createdAt.slice(0, 10)}</time>
			</div>
			{#if card.summary}<p dir="auto">{card.summary}</p>{/if}
			<details>
				<summary>Record details</summary>
				<dl>
					<dt>Address</dt>
					<dd>{card.uri}</dd>
					<dt>Version</dt>
					<dd>{card.cid}</dd>
				</dl>
			</details>
		</article>
		{@render children()}
	</main>
</div>

<style>
	main.m-page__main {
		max-width: 760px;
		padding-top: 24px;
		overflow-wrap: anywhere;
	}
	article.m-character__root {
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		padding: clamp(20px, 5vw, 40px);
		margin-block: 16px;
	}
	h1.m-character__name {
		margin: 0 0 8px;
		font-size: calc(40px * var(--name-adjust, 1));
		line-height: 1.1;
	}
	p {
		white-space: pre-wrap;
		font: 1.125rem/1.65 var(--font-reading);
		margin: 0;
	}
	time,
	details {
		color: var(--ink-muted);
		font: 400 14px/1.5 var(--font-ui);
	}
	summary {
		cursor: pointer;
		color: var(--ink);
	}
	dd {
		margin: 0 0 10px;
		font-family: var(--font-mono);
	}
</style>
