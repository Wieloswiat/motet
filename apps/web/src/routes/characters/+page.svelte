<script lang="ts">
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import PersonalCard from './PersonalCard.svelte';
	import CharacterForm from './CharacterForm.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const worldDid = $derived(encodeURIComponent(data.context?.world ?? ''));
	const pageRef = { world: 'motet' };

	const collection = $derived(
		data.context ? resolve(`/characters?world=${worldDid}`) : resolve('/characters')
	);
</script>

<svelte:head><title>Characters · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<header>
			<h1>{data.context ? 'Personal characters' : 'Characters'}</h1>
			{#if data.context}
				<a
					class="m-button m-button--variant_text m-button--size_sm"
					href={resolve('/w/[world]/characters', { world: worldDid })}
				>
					<span class="m-icon" aria-hidden="true">arrow_back</span>World characters
				</a>
			{/if}
			{#if data.session}<a
					class="m-button m-button--variant_tonal m-button--size_sm"
					href="#published">Your cards</a
				>{/if}
		</header>
		{#if data.session}
			{#if data.context}
				<p>Publishing here creates a public card without listing it in a World.</p>
			{/if}
			<div class="shelf">
				{#key JSON.stringify([data.session.did, worldDid])}
					<CharacterForm player={data.session} context={data.context} />
				{/key}
				<section id="published" aria-label="Published characters">
					<header>
						<h2>Your public cards</h2>
						{#if data.context}
							<a
								class="m-button m-button--variant_tonal m-button--size_sm"
								data-sveltekit-preload-data="false"
								href={resolve('/w/[world]/characters/new', { world: worldDid })}
							>
								<span class="m-icon" aria-hidden="true">add</span>New character for this World
							</a>
						{/if}
					</header>
					{#if data.listing}
						<div class="cards">
							{#each data.listing.characters as card (card.uri)}
								<PersonalCard {card} player={data.session} context={data.context} />
							{:else}
								<p>{data.older ? 'No more characters.' : 'No public characters yet.'}</p>
							{/each}
						</div>
						{#if data.older || data.listing.cursor}
							<nav aria-label="Character pages">
								{#if data.older}<a
										class="m-button m-button--variant_text"
										href={resolve(`/characters?world=${worldDid}#published`)}>Newest</a
									>{/if}
								{#if data.listing.cursor}<a
										class="m-button m-button--variant_text"
										href={resolve(
											`/characters?world=${worldDid}&cursor=${encodeURIComponent(data.listing.cursor)}#published`
										)}>Older characters</a
									>{/if}
							</nav>
						{/if}
					{:else}
						<p role="alert">
							Could not load your characters. <a href={collection} data-sveltekit-reload
								>Try again</a
							>
						</p>
					{/if}
				</section>
			</div>
		{:else if !data.sessionUnavailable}
			<a
				class="m-button m-button--variant_tonal"
				href={resolve(`/sign-in?returnTo=${encodeURIComponent(collection)}`)}
				>Sign in to see your characters</a
			>
		{/if}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: clamp(24px, 5vw, 56px);
	}
	header {
		display: flex;
		align-items: center;
		gap: 12px;
		flex-wrap: wrap;
		margin-bottom: 20px;
	}
	#published {
		scroll-margin-top: 96px;
		min-width: 0;
	}
	h2 {
		margin: 0 auto 0 0;
		font: var(--text-ui-title);
	}
	h1 {
		margin: 0 auto 0 0;
		font: 600 20px/28px var(--font-ui);
	}
	.shelf,
	.cards {
		display: grid;
		align-items: start;
		gap: 20px;
		overflow-wrap: anywhere;
	}
	@container (min-width: 850px) {
		.shelf {
			grid-template-columns: minmax(480px, 60%) minmax(0, 1fr);
		}
	}
	.cards {
		grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr));
		gap: 16px;
	}
	nav {
		margin-top: 16px;
	}
</style>
