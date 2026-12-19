<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { readRecentWorlds, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { world } from '#lib/motet/world.js';
	import Continue from './Continue.svelte';
	import { parseWorldTarget } from './world-target.js';
	import type { PageProps } from './$types';

	let { data }: { data?: Pick<PageProps['data'], 'memberPlay' | 'session'> } = $props();
	let lookupOpen = $state(false);
	let lookupInput: HTMLInputElement;
	let actor = $state('');
	let targetError = $state('');
	let recentWorlds = $state<RecentWorld[]>([]);

	const pageRef = { world: 'motet' };

	onMount(() => {
		recentWorlds = readRecentWorlds();
	});

	async function toggleLookup(): Promise<void> {
		lookupOpen = !lookupOpen;

		if (lookupOpen) {
			await tick();
			lookupInput.focus();
		}
	}

	async function openWorld(event: SubmitEvent): Promise<void> {
		event.preventDefault();
		const parsed = parseWorldTarget(actor);

		if (!parsed.ok) {
			targetError = parsed.message;
			lookupInput.focus();

			return;
		}

		targetError = '';
		await goto(resolve('/w/[world]', { world: parsed.actor }));
	}
</script>

<svelte:head>
	<title>Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-page__root home-root">
	<main class="m-page__main home-main" id="main-content" tabindex="-1">
		<section class="shelf" aria-labelledby="recent-worlds-heading">
			<div class="shelf-heading">
				<h1 id="recent-worlds-heading">Recent Worlds</h1>
				<div class="shelf-actions">
					<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/new-world')}>
						<span class="m-icon" aria-hidden="true">add</span><span>Start a World</span>
					</a>
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						aria-expanded={lookupOpen}
						aria-controls="world-lookup"
						onclick={toggleLookup}
					>
						<span class="m-icon" aria-hidden="true">search</span><span>Find a World</span>
					</button>
				</div>
			</div>

			<div id="world-lookup" hidden={!lookupOpen}>
				<form class="lookup" onsubmit={openWorld} novalidate>
					<div class="lookup-fields">
						<div class="m-field__root lookup-field">
							<label class="m-field__label" for="world-actor">World handle or DID</label>
							<div class="m-input__root">
								<input
									class="m-input__control"
									id="world-actor"
									name="world"
									bind:this={lookupInput}
									bind:value={actor}
									type="text"
									autocomplete="off"
									autocapitalize="none"
									spellcheck="false"
									aria-invalid={targetError ? 'true' : undefined}
									aria-describedby={targetError ? 'world-actor-error' : undefined}
									required
								/>
							</div>
						</div>
						<button class="m-button m-button--variant_outline" type="submit">Open World</button>
					</div>
					{#if targetError}
						<p class="form-error" id="world-actor-error" role="alert">{targetError}</p>
					{/if}
				</form>
				{#if data?.memberPlay === 'available'}
					<a
						class="m-button m-button--variant_text m-button--size_sm"
						href={resolve('/play/continue')}
						data-sveltekit-reload
					>
						Open with member access
					</a>
				{:else if data?.memberPlay === 'unavailable'}
					<p>Member access checks are unavailable. Try again, or look up a public World.</p>
				{/if}
			</div>

			{#if recentWorlds.length > 0}
				<ul class="recent-list">
					{#each recentWorlds as entry (entry.actor)}
						<li>
							<a class="recent-row" href={resolve('/w/[world]', { world: entry.actor })}>
								<span class="m-icon recent-icon" aria-hidden="true">public</span>
								<span class="recent-label">
									<span class="recent-name">{entry.name}</span>
									{#if entry.actor !== entry.name}
										<span class="recent-address">{entry.actor}</span>
									{/if}
								</span>
								<span class="m-icon recent-chevron" aria-hidden="true">chevron_right</span>
							</a>
						</li>
					{/each}
				</ul>
			{:else}
				<div class="empty-shelf">
					<span class="m-icon recent-icon" aria-hidden="true">history</span>
					<p>No recent Worlds yet.</p>
				</div>
			{/if}
		</section>
		{#if data?.session}
			{#key data.session.did}<Continue account={data.session.did} />{/key}
		{/if}
	</main>
</div>

<style>
	.home-root {
		display: flex;
		flex-direction: column;
	}
	.home-main {
		box-sizing: border-box;
		width: 100%;
		max-width: 920px;
		margin-inline: auto;
		padding: clamp(24px, 5vw, 56px) clamp(16px, 4vw, 32px) 56px;
	}
	.shelf {
		display: grid;
		gap: 16px;
	}
	.shelf-heading,
	.shelf-actions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px 8px;
	}
	.shelf-heading {
		justify-content: space-between;
		column-gap: 16px;
	}
	.shelf-heading h1 {
		margin: 0;
		font: 600 20px/28px var(--font-ui);
		color: var(--ink);
	}
	.shelf-actions .m-button {
		min-block-size: 40px;
	}
	.lookup {
		display: grid;
		gap: 8px;
	}
	.lookup-fields {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 8px 12px;
	}
	.lookup-field {
		flex: 1 1 240px;
		max-width: 440px;
		min-width: 0;
	}
	.form-error {
		margin: 0;
		font-size: 13px;
		color: var(--danger-ink, var(--ink));
	}
	.empty-shelf,
	.recent-list {
		margin: 0;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
	}
	.empty-shelf {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 24px 16px;
		border-style: dashed;
		color: var(--ink-muted);
	}
	.empty-shelf p {
		margin: 0;
		font: 400 14px/20px var(--font-ui);
	}
	.recent-list {
		padding: 0;
		list-style: none;
		background: var(--surface);
	}
	.recent-list li + li {
		border-block-start: 1px solid var(--line);
	}
	.recent-row {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: 12px;
		padding: 12px 16px;
		border-radius: var(--radius-lg);
		color: var(--ink);
		text-decoration: none;
	}
	.recent-row:hover .recent-name {
		text-decoration: underline;
	}
	.recent-row:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: -2px;
	}
	.recent-label {
		display: grid;
		gap: 2px;
		overflow-wrap: anywhere;
	}
	.recent-name {
		font: 600 15px/20px var(--font-ui);
	}
	.recent-address {
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.recent-icon {
		display: grid;
		place-items: center;
		width: 36px;
		height: 36px;
		border: 1px solid var(--line);
		border-radius: 50%;
		background: var(--surface);
		color: var(--ink-muted);
	}
	.recent-chevron {
		color: var(--ink-muted);
	}
</style>
