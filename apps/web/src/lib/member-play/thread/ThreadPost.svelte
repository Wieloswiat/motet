<script lang="ts">
	import type { Snippet } from 'svelte';
	import WorldRoll from '#lib/components/WorldRoll.svelte';
	import type { MemberPlace } from '../api.js';
	import { displayedProse, quotePrefix } from '../prose/format.js';
	import PrivateProse from '../PrivateProse.svelte';

	let {
		entry,
		character,
		player,
		date,
		focus,
		unmuted,
		children,
		onquote
	}: {
		entry: Extract<MemberPlace, { kind: 'post' }>;
		character?: string;
		player: string;
		date?: string;
		focus: boolean;
		unmuted: boolean;
		children?: Snippet;
		onquote?: (text: string) => void;
	} = $props();

	let source = $state(false);
	const quoteText = $derived(displayedProse(entry.body));
	const quotable = $derived(!source && !!quotePrefix(quoteText));
	const ooc = $derived(entry.register === 'out-of-character');
	const lane = $derived(ooc ? 'ooc' : 'ic');
	const initial = $derived((character ?? player).replace(/^@/, '').match(/^./u)?.[0].toUpperCase());
</script>

{#snippet avatar(small: boolean)}
	<span
		class="m-avatar m-avatar--kind_{character ? 'character' : 'account'} m-avatar--size_{small
			? 'sm'
			: ooc
				? 'md'
				: 'lg'}"
		aria-hidden="true">{initial}</span
	>
{/snippet}

{#snippet identity()}
	<details>
		<summary><bdi>{player}</bdi></summary>
		<bdi>{entry.author}</bdi>
	</details>
{/snippet}

<article
	class="m-post__root m-post__root--lane_{lane} m-marked"
	class:focus
	aria-label={character ? `Post by ${player} as ${character}` : `Post by ${player}`}
>
	{#if !focus}
		<div class="m-post__portrait">{@render avatar(false)}</div>
	{/if}
	<div class="m-post__main">
		<header class="m-post__header m-post__header--lane_{lane}">
			{#if !focus}
				<div class="m-post__mini">{@render avatar(true)}</div>
			{/if}
			<div class="m-post__speaker">
				{#if character}
					<bdi class="m-post__name m-post__name--lane_ic">{character}</bdi>
				{:else}
					{@render identity()}
				{/if}
			</div>
			<div class="m-post__author">
				<span class="m-icon" aria-hidden="true">{ooc ? 'chat' : 'edit_note'}</span>
				{#if character && entry.npcName}<span>NPC</span>{/if}
				{#if character}{@render identity()}{/if}
				<span>Place {entry.place.seq + 1}</span>
				{#if entry.place.epoch > 0}<span>Epoch {entry.place.epoch}</span>{/if}
				<span>{ooc ? 'Out of character' : 'In character'}</span>
			</div>
			{#if entry.createdAt && !focus}
				<div class="m-post__meta"><time datetime={entry.createdAt}>{date}</time></div>
			{/if}
		</header>
		<div class="m-post__body m-post__body--lane_{lane}">
			<PrivateProse body={entry.body} {ooc} bind:source />
		</div>
		{#if entry.roll}<WorldRoll roll={entry.roll} requested={unmuted && entry.answeredRoll} />{/if}
		<div class="m-post__actions m-post__actions--lane_{lane}">
			{#if onquote && quotable}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={(event) => {
						if (event.currentTarget.isConnected && quotable) onquote?.(quoteText);
					}}><span class="m-icon" aria-hidden="true">format_quote</span>Quote</button
				>
			{/if}
			{@render children?.()}
		</div>
	</div>
</article>

<style>
	.m-post__actions:empty {
		display: none;
	}
	.m-post__actions {
		flex-wrap: wrap;
	}
	.focus {
		grid-template-columns: minmax(0, 1fr);
	}
	.focus .m-post__header {
		display: flex;
		flex-wrap: wrap;
	}
	.m-post__main {
		padding-bottom: 8px;
	}
	:global([data-post='dossier']) .m-post__main {
		padding-bottom: 16px;
	}
	details {
		min-width: 0;
		font: 500 13px/1.5 var(--font-ui);
		overflow-wrap: anywhere;
	}
	summary {
		cursor: pointer;
		color: var(--ink);
	}
	.m-post__speaker summary {
		font: 600 16px/1.35 var(--font-ui);
	}
	details > bdi {
		color: var(--ink-muted);
		user-select: all;
	}
	time {
		white-space: normal;
		max-width: 16ch;
		line-height: 1.35;
		overflow-wrap: anywhere;
	}
	@container stream (max-width: 600px) {
		.m-post__actions button {
			min-height: 44px;
		}
		.m-post__header {
			grid-template-areas: 'mini speaker meta' 'author author author';
			column-gap: 6px;
		}
		:global([data-portrait='none']) .m-post__header {
			grid-template-areas: 'speaker meta' 'author author';
		}
		.m-post__root--lane_ooc {
			grid-template-columns: minmax(0, 1fr);
		}
		.m-post__meta {
			margin: 0;
		}
		time {
			max-width: 12ch;
			font-size: 12px;
		}
	}
</style>
