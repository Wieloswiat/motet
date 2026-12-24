<script lang="ts">
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import { accountLabel } from '#lib/components/accounts.js';
	import CharacterForm from './CharacterForm.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
</script>

<svelte:head><title>Characters · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<h1>Characters</h1>
		{#if data.session}
			<div class="shelf">
				{#key data.session.did}
					<CharacterForm player={data.session} />
				{/key}
				<section aria-label="Published characters">
					{#if data.listing}
						<div class="cards">
							{#each data.listing.characters as card (card.uri)}
								<article class="m-character__root m-ornamented m-marked">
									<div class="m-character__portrait" aria-hidden="true">
										<span class="m-icon">person</span>
									</div>
									<div class="m-character__body">
										<h2 class="m-character__name" dir="auto">{card.name}</h2>
										{#if card.sheet?.epithet || card.summary}<p
												class="m-character__epithet"
												dir="auto"
											>
												{card.sheet?.epithet || card.summary}
											</p>{/if}
										<span class="m-character__owner">Played by {accountLabel(data.session)}</span>
									</div>
									<div class="m-character__foot">
										<span class="m-chip m-chip--kind_fact"
											><span class="m-icon" aria-hidden="true">public</span>Public</span
										>
										<a
											class="m-button m-button--variant_text m-button--size_sm"
											href={resolve('/characters/[rkey]', { rkey: card.rkey })}
											>Full card<span class="m-icon" aria-hidden="true">arrow_forward</span></a
										>
									</div>
								</article>
							{:else}
								<p>{data.older ? 'No more characters.' : 'No public characters yet.'}</p>
							{/each}
						</div>
						{#if data.older || data.listing.cursor}
							<nav aria-label="Character pages">
								{#if data.older}<a
										class="m-button m-button--variant_text"
										href={resolve('/characters')}>Newest</a
									>{/if}
								{#if data.listing.cursor}<a
										class="m-button m-button--variant_text"
										href={resolve(`/characters?cursor=${encodeURIComponent(data.listing.cursor)}`)}
										>Older characters</a
									>{/if}
							</nav>
						{/if}
					{:else}
						<p role="alert">
							Could not load your characters. <a href={resolve('/characters')} data-sveltekit-reload
								>Try again</a
							>
						</p>
					{/if}
				</section>
			</div>
		{:else if !data.sessionUnavailable}
			<a class="m-button m-button--variant_tonal" href={resolve('/sign-in?returnTo=/characters')}
				>Sign in to see your characters</a
			>
		{/if}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: clamp(24px, 5vw, 56px);
	}
	h1 {
		margin: 0 0 20px;
		font: 600 20px/28px var(--font-ui);
	}
	.shelf,
	.cards {
		display: grid;
		align-items: start;
		gap: 20px;
		overflow-wrap: anywhere;
	}
	@container (min-width: 720px) {
		.shelf {
			grid-template-columns: minmax(280px, 32%) minmax(0, 1fr);
		}
	}
	.cards {
		grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr));
		gap: 16px;
	}
	.m-character__portrait {
		display: grid;
		place-items: center;
		color: var(--ornament);
	}
	.m-character__portrait .m-icon {
		font-size: 44px;
	}
	.m-character__epithet {
		margin: 4px 0 0;
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 4;
		line-clamp: 4;
		overflow: hidden;
	}
	.m-character__foot {
		justify-content: space-between;
	}
	nav {
		margin-top: 16px;
	}
</style>
