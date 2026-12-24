<script lang="ts">
	import { onDestroy } from 'svelte';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_listworldcharacters as directory } from '@motet/lexicons';
	import { portraitUrl } from '../../../characters/portrait.js';
	import CharacterMark from '../../../characters/CharacterMark.svelte';

	let {
		entry,
		world,
		mine,
		list
	}: { entry: directory.Entry; world: string; mine: boolean; list: boolean } = $props();

	const card = $derived(entry.card);
	const src = $derived(portraitUrl(entry.author, card));

	const player = $derived(
		mine ? 'You' : entry.handle ? `@${entry.handle}` : (entry.displayName ?? entry.author)
	);

	const scenes = $derived(`${entry.sceneCount} ${entry.sceneCount === 1 ? 'scene' : 'scenes'}`);
	let held = $state(false);
	let suppressClick = false;
	let timer: ReturnType<typeof setTimeout>;

	function release() {
		clearTimeout(timer);
		held = false;
	}

	function start(event: PointerEvent) {
		release();
		suppressClick = false;

		if (event.pointerType === 'mouse' || list) return;
		timer = setTimeout(() => {
			held = true;
			suppressClick = true;
		}, 350);
	}

	onDestroy(release);
</script>

<a
	class={list ? 'row' : 'tile'}
	href={resolve('/w/[world]/characters/[author]/[rkey]', {
		world: encodeURIComponent(world),
		author: encodeURIComponent(entry.author),
		rkey: card.rkey
	})}
	data-held={held || undefined}
	onpointerdown={start}
	onpointerup={release}
	onpointerleave={release}
	onpointercancel={release}
	oncontextmenu={(event) => {
		if (suppressClick) event.preventDefault();
	}}
	onclick={(event) => {
		if (suppressClick && event.detail) event.preventDefault();
		suppressClick = false;
	}}
>
	{#if list}
		<span class="m-avatar m-avatar--kind_character m-avatar--size_md" aria-hidden="true"
			><CharacterMark name={card.name} {src} /></span
		>
	{:else}
		<span class="portrait">
			<CharacterMark name={card.name} {src} />
			<span class="info">
				{#if card.sheet?.traits}<span dir="auto">{card.sheet.traits}</span>{/if}
				<span>{scenes}</span>
				<span dir="auto">{player}</span>
			</span>
		</span>
	{/if}
	<span class="identity"
		><span class="name" dir="auto">{card.name}</span>
		{#if card.sheet?.epithet}<span class="epithet" dir="auto">{card.sheet.epithet}</span>{/if}
	</span>
	{#if list}
		<span class="sub" dir="auto">{card.sheet?.affiliation ?? ''}</span>
		<span class="sub" dir="auto">{player}</span>
		<span class="sub">{scenes}</span>
	{/if}
</a>

<style>
	a {
		color: var(--ink);
		text-decoration: none;
		min-width: 0;
	}
	.tile {
		display: flex;
		flex-direction: column;
		-webkit-touch-callout: none;
		user-select: none;
	}
	.m-avatar {
		position: relative;
		overflow: hidden;
	}
	.portrait {
		position: relative;
		display: block;
		overflow: hidden;
		aspect-ratio: 3/4;
		margin-bottom: 10px;
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		corner-shape: var(--frame-shape, var(--corner-shape));
		box-shadow: var(--elevation-1);
		transition: box-shadow var(--dur-effects-fast) var(--ease-effects-fast);
	}
	.tile:hover .portrait {
		box-shadow: var(--elevation-3);
	}
	.tile:focus-visible .portrait {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.identity {
		display: grid;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.name {
		font-family: var(--font-name, var(--font-display));
		font-variation-settings: var(--name-axes, normal);
		font-weight: 600;
		font-size: calc(17px * var(--name-adjust, 1));
		line-height: 1.25;
		letter-spacing: var(--name-tracking, 0);
		text-transform: var(--name-case, none);
	}
	.epithet,
	.sub {
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.tile .epithet {
		margin-top: 2px;
	}
	.info {
		position: absolute;
		inset: auto 0 0;
		display: grid;
		gap: 2px;
		padding: 44px 12px 12px;
		font: 500 12.5px/17px var(--font-ui);
		color: #fff;
		background-image: linear-gradient(
			to bottom,
			transparent,
			rgb(8 10 16 / 0.76) 44%,
			rgb(8 10 16 / 0.88)
		);
		opacity: 0;
		transition: opacity var(--dur-effects-fast) var(--ease-effects-fast);
	}
	.info span,
	.row .epithet,
	.sub {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.tile:is(:focus-visible, [data-held]) .info {
		opacity: 1;
	}
	@media (hover: hover) {
		.tile:hover .info {
			opacity: 1;
		}
	}
	.row {
		display: grid;
		grid-template-columns: 40px minmax(0, 2.4fr) minmax(0, 1fr) minmax(0, 1.4fr) 72px;
		gap: 14px;
		align-items: center;
		padding: 10px 12px;
		border-bottom: 1px solid var(--line);
	}
	.row:hover {
		background-color: var(--surface-quiet);
	}
	.row .name {
		font-size: calc(16px * var(--name-adjust, 1));
	}
	@media (max-width: 720px) {
		.tile .name {
			font-size: calc(15px * var(--name-adjust, 1));
		}
		.tile .epithet,
		.sub:not(:last-child) {
			display: none;
		}
		.row {
			grid-template-columns: 40px minmax(0, 1fr) auto;
		}
		.info {
			padding-inline: 6px;
		}
	}
</style>
