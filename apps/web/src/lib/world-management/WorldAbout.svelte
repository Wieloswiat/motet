<script lang="ts">
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import type { Snippet } from 'svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { facts, contentLines } from './about.js';

	let {
		world,
		children,
		rail,
		scenesFirst = false
	}: {
		world: defs.World;
		children?: Snippet;
		rail?: Snippet;
		scenesFirst?: boolean;
	} = $props();

	const prefs = localPreferences();
	const config = $derived(world.config);

	const recruiting = $derived(
		!config?.archived && (world.joinPolicy === 'open' || world.joinPolicy === 'approval')
			? config?.recruiting
			: undefined
	);

	const hasNotice = $derived(
		recruiting?.title ||
			recruiting?.notice ||
			recruiting?.closesAt ||
			recruiting?.seats !== undefined
	);

	const sidebar = $derived(rail || hasNotice || config?.tags?.length);
</script>

{#snippet chips(tags: string[], icon = '')}
	<div class="chips">
		{#each tags as tag (tag)}
			<span class="m-chip m-chip--kind_fact" class:m-chip--tone_danger={icon === 'block'}>
				{#if icon}<span class="m-icon" aria-hidden="true">{icon}</span>{/if}<bdi>{tag}</bdi>
			</span>
		{/each}
	</div>
{/snippet}

<div class:m-world__layout={!!sidebar}>
	<div class="stream">
		{#if scenesFirst}{@render children?.()}{/if}
		{#if world.description}
			<section>
				<h2 class="m-flanked">About</h2>
				<p class="m-prose m-prose--lead" dir="auto">{world.description}</p>
			</section>
		{/if}
		{#if config && facts.some(([key]) => config?.[key])}
			<section>
				<h2>At the table</h2>
				<dl class="m-datalist__root m-datalist__root--variant_ruled">
					{#each facts as [key, label] (key)}
						{#if config[key]}
							<div class="m-datalist__item m-datalist__item--variant_ruled">
								<dt class="m-datalist__label m-datalist__label--variant_ruled">{label}</dt>
								<dd class="m-datalist__value m-datalist__value--variant_ruled" dir="auto">
									{config[key]}
								</dd>
							</div>
						{/if}
					{/each}
				</dl>
			</section>
		{/if}
		{#if config && contentLines.some(([key]) => config?.[key]?.length)}
			<section>
				<h2>Content</h2>
				<dl class="lines">
					{#each contentLines as [key, label, icon] (key)}
						{@const items = config[key]}
						{#if items?.length}
							<dt>{label}</dt>
							<dd>{@render chips(items, icon)}</dd>
						{/if}
					{/each}
				</dl>
			</section>
		{/if}
		{#if config?.rules}
			<details id="table-rules" class="m-accordion__item m-accordion__item--variant_framed" open>
				<summary class="m-accordion__trigger m-accordion__trigger--variant_framed">
					<span class="m-icon" aria-hidden="true">gavel</span>
					<span class="m-accordion__title">Table rules</span>
					<span class="m-icon m-accordion__indicator" aria-hidden="true">expand_more</span>
				</summary>
				<p class="m-accordion__content m-accordion__content--variant_framed" dir="auto">
					{config.rules}
				</p>
			</details>
		{/if}
		{#if !scenesFirst}{@render children?.()}{/if}
	</div>
	{#if sidebar}
		<aside class="m-world__rail" aria-label="World information">
			{@render rail?.()}
			{#if recruiting && hasNotice}
				<section class="m-ornamented m-pad listing">
					<h2 dir="auto">{recruiting.title || 'Recruiting'}</h2>
					{#if recruiting.notice}<p dir="auto">{recruiting.notice}</p>{/if}
					{#if recruiting.seats !== undefined}<span class="m-meta"
							><span class="m-icon" aria-hidden="true">group</span>Player limit: {recruiting.seats}</span
						>{/if}
					{#if recruiting.closesAt}
						<span class="m-meta"
							><span class="m-icon" aria-hidden="true">event</span><time
								datetime={recruiting.closesAt}
								>Deadline: {prefs.dateLabel(recruiting.closesAt)}</time
							></span
						>
					{/if}
				</section>
			{/if}
			{#if config?.tags?.length}
				<section>
					<h2>Tags</h2>
					{@render chips(config.tags)}
				</section>
			{/if}
		</aside>
	{/if}
</div>

<style>
	.stream,
	aside,
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		align-content: start;
		gap: 12px;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.stream {
		gap: 40px;
		max-width: 820px;
	}
	aside {
		gap: 24px;
	}
	details {
		scroll-margin-top: calc(var(--chrome-offset) + 12px);
	}
	details p {
		font: var(--text-read-small);
	}
	.listing {
		background-color: var(--surface-raised);
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		box-shadow: var(--elevation-2), var(--edge-light);
	}
	.m-world__layout {
		row-gap: 24px;
	}
	.stream :global(h2) {
		margin: 0;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		text-wrap: balance;
		font: var(--display-weight) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
	}
	aside :global(h2) {
		margin: 0;
		font: var(--text-ui-label);
		color: var(--ink-muted);
		text-transform: none;
		letter-spacing: normal;
	}
	p {
		margin: 0;
		white-space: pre-wrap;
	}
	.m-meta,
	.m-chip {
		white-space: normal;
		height: auto;
		max-width: 100%;
	}
	.m-chip {
		padding-block: 4px;
	}
	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.lines {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		gap: 12px 20px;
	}
	.lines dt {
		font-weight: 600;
		padding-top: 4px;
	}
	@container (max-width:420px) {
		.lines {
			grid-template-columns: minmax(0, 1fr);
			gap: 6px;
		}
	}
</style>
