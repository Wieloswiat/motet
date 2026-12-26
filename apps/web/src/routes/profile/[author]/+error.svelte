<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { playerDid } from '#lib/components/players.js';
	import PageError from '../../+error.svelte';

	const author = $derived(page.params.author ?? '');
	const missing = $derived(page.status === 404 && playerDid(author));
</script>

<svelte:head
	>{#if missing}<title>Profile unavailable · Motet</title>{/if}</svelte:head
>

{#if missing}
	{@const by = encodeURIComponent(author)}
	<div class="m-page__root m-page__root--ground_canvas">
		<main class="m-page__main" id="main-content" tabindex="-1">
			<h1>Profile unavailable</h1>
			<p>{page.error?.message}</p>
			<nav aria-label="Public search" data-sveltekit-preload-data="false">
				{#if page.data.session?.did === author}
					<a class="m-button m-button--variant_tonal" href={resolve('/settings#profile')}
						>Edit profile</a
					>
				{/if}
				<a
					class="m-button m-button--variant_text"
					href={resolve(`/search?kind=characters&by=${by}&sort=newest`)}
				>
					<span class="m-icon" aria-hidden="true">theater_comedy</span>Search public characters
				</a>
				<a
					class="m-button m-button--variant_text"
					href={resolve(`/search?kind=posts&by=${by}&sort=newest`)}
				>
					<span class="m-icon" aria-hidden="true">forum</span>Search public posts
				</a>
			</nav>
		</main>
	</div>
{:else}
	<PageError />
{/if}

<style>
	main.m-page__main {
		max-width: 640px;
		padding-top: clamp(24px, 5vw, 56px);
	}
	h1 {
		font: 600 24px/30px var(--font-ui);
	}
	p {
		color: var(--ink-muted);
	}
	nav {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}
</style>
