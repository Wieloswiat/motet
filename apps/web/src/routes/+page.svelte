<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import AccountBar from '#lib/components/AccountBar.svelte';
	import { readRecentWorlds, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';
	import { parseWorldTarget } from './world-target.js';

	let { data }: PageProps = $props();
	let actor = $state('');
	let targetError = $state('');
	let recentWorlds = $state<RecentWorld[]>([]);

	const pageRef = { world: 'motet' };

	onMount(() => {
		recentWorlds = readRecentWorlds();
	});

	async function openWorld(event: SubmitEvent): Promise<void> {
		event.preventDefault();
		const parsed = parseWorldTarget(actor);

		if (!parsed.ok) {
			targetError = parsed.message;

			return;
		}

		targetError = '';
		await goto(resolve('/w/[world]', { world: parsed.actor }));
	}
</script>

<svelte:head>
	<title>Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-page__root m-page__root--ground_canvas home-root">
	<header class="home-header">
		<span class="wordmark">motet</span>
		<nav aria-label="Account">
			<AccountBar session={data.session} showSignedOutLabel />
		</nav>
	</header>

	<main class="m-page__main home-main" id="main-content" tabindex="-1">
		<section class="hero" aria-labelledby="home-heading">
			<h1 id="home-heading">Motet</h1>
			<p class="lead">
				Play-by-forum roleplaying. Your posts and characters belong to your account, and each World
				keeps its scenes in order.
			</p>
			{#if data.session}
				<p class="account-did">{data.session.did}</p>
			{/if}
		</section>

		<div class="cards">
			<section class="home-card" aria-labelledby="start-world-heading">
				<div class="card-copy">
					<h2 id="start-world-heading">Create a new World</h2>
					<p>
						Reserve a World handle, save an encrypted recovery key on this device, and open public
						scenes.
					</p>
				</div>
				<div class="card-actions">
					<a class="m-button m-button--variant_filled" href={resolve('/new-world')}>
						Start a World
					</a>
				</div>
			</section>

			<section class="home-card" aria-labelledby="open-world-heading">
				<div class="card-copy">
					<h2 id="open-world-heading">Visit an existing World</h2>
					<p>Enter a World’s handle or DID to read its public scenes or join play.</p>
				</div>
				<form class="world-form" onsubmit={openWorld} novalidate>
					<div class="m-field__root">
						<label class="m-field__label" for="world-actor">World handle or DID</label>
						<div class="m-input__root">
							<input
								class="m-input__control"
								id="world-actor"
								name="world"
								bind:value={actor}
								type="text"
								placeholder="your-world.example.com or did:plc:…"
								autocomplete="off"
								autocapitalize="none"
								spellcheck="false"
								aria-invalid={targetError ? 'true' : undefined}
								aria-describedby={targetError ? 'world-actor-error' : undefined}
								required
							/>
						</div>
					</div>
					{#if targetError}
						<p class="form-error" id="world-actor-error" role="alert">{targetError}</p>
					{/if}
					<div class="card-actions">
						<button class="m-button m-button--variant_outline" type="submit">Open World</button>
					</div>
				</form>
			</section>
		</div>

		{#if recentWorlds.length > 0}
			<section class="recent" aria-labelledby="recent-worlds-heading">
				<h2 id="recent-worlds-heading">Recent Worlds</h2>
				<div class="recent-list">
					{#each recentWorlds as entry (entry.actor)}
						<a
							class="m-scene-row__root m-scene-row__root--unread_false recent-row"
							href={resolve('/w/[world]', { world: entry.actor })}
						>
							<span class="m-scene-row__marker" aria-hidden="true"></span>
							<span class="m-scene-row__main">
								<span class="m-scene-row__title">{entry.name}</span>
								<span class="m-scene-row__where">{entry.actor}</span>
							</span>
						</a>
					{/each}
				</div>
			</section>
		{/if}

		<footer class="home-footer">
			<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/design')}>
				Design system &amp; sample screens
			</a>
		</footer>
	</main>
</div>

<style>
	.home-root {
		box-sizing: border-box;
		min-height: 100dvh;
		display: flex;
		flex-direction: column;
	}
	.home-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 12px 24px;
		max-width: 920px;
		width: 100%;
		box-sizing: border-box;
		margin: 0 auto;
		padding: 20px 24px 0;
	}
	.wordmark {
		font: 600 20px/1 var(--font-ui);
		letter-spacing: -0.02em;
		color: var(--ink);
	}
	.home-main {
		max-width: 920px;
		width: 100%;
		box-sizing: border-box;
		margin: 0 auto;
		padding: 40px 24px 56px;
		display: flex;
		flex-direction: column;
		gap: 32px;
	}
	.hero {
		display: flex;
		flex-direction: column;
		gap: 10px;
		max-width: 640px;
	}
	.hero h1 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight, 600);
		font-size: calc(40px * var(--display-adjust, 1));
		line-height: 1.1;
		color: var(--ink);
	}
	.lead {
		margin: 0;
		font-size: 16px;
		line-height: 1.55;
		color: var(--ink-muted);
	}
	.account-did {
		margin: 0;
		font-size: 13px;
		color: var(--ink-muted);
		overflow-wrap: anywhere;
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(320px, 100%), 1fr));
		gap: 20px;
		align-items: stretch;
	}
	.home-card {
		display: flex;
		flex-direction: column;
		justify-content: space-between;
		gap: 20px;
		padding: 24px;
		background-color: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-xl);
		corner-shape: var(--corner-shape);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.card-copy {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
	.card-copy h2 {
		margin: 0;
		font: 600 20px/26px var(--font-ui);
		color: var(--ink);
	}
	.card-copy p {
		margin: 0;
		font-size: 14px;
		line-height: 1.5;
		color: var(--ink-muted);
	}
	.world-form {
		display: flex;
		flex-direction: column;
		gap: 14px;
	}
	.form-error {
		margin: 0;
		font-size: 13px;
		color: var(--danger-ink, var(--ink));
	}
	.card-actions {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
		align-items: center;
	}
	.recent {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
	.recent h2 {
		margin: 0;
		font: 600 18px/24px var(--font-ui);
		color: var(--ink);
	}
	.recent-list {
		display: flex;
		flex-direction: column;
		background-color: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
		overflow: hidden;
	}
	.recent-row {
		grid-template-columns: 3px minmax(0, 1fr);
	}
	.home-footer {
		display: flex;
		align-items: center;
		padding-top: 12px;
		border-top: 1px solid var(--line);
	}
</style>
