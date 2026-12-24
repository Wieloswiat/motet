<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
</script>

<svelte:head>
	<title>{page.status} · Motet</title>
</svelte:head>

<div class="m-page__root m-page__root--ground_canvas error-root">
	<main class="m-page__main error-main" id="main-content" tabindex="-1">
		<section class="error-card" aria-labelledby="error-heading">
			<p class="error-code">{page.status}</p>
			<h1 id="error-heading">
				{page.status === 404 ? 'Page not found' : 'Something went wrong'}
			</h1>
			<p class="error-message">
				{page.error?.message ||
					(page.status === 404
						? 'This World, scene, or page could not be found.'
						: 'Motet could not load this page. Try again in a moment.')}
			</p>
			<div class="error-actions">
				<a class="m-button m-button--variant_filled" href={resolve('/')}>Home</a>
				{#if page.status === 404 && page.data.memberPlayEnabled && page.data.session}
					<a class="m-button" href={resolve('/play/continue')}>Your Worlds and invitations</a>
				{/if}
			</div>
		</section>
	</main>
</div>

<style>
	.error-root {
		min-height: 100dvh;
		display: flex;
		flex-direction: column;
	}
	.error-main {
		max-width: 560px;
		margin: auto;
		padding-top: 32px;
	}
	.error-card {
		display: grid;
		gap: 12px;
		padding: 28px;
		background-color: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-xl);
		corner-shape: var(--corner-shape);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.error-code {
		margin: 0;
		font: 600 13px/18px var(--font-mono);
		color: var(--ink-muted);
	}
	.error-card h1 {
		margin: 0;
		font: 600 24px/30px var(--font-ui);
		color: var(--ink);
	}
	.error-message {
		margin: 0;
		font-size: 14px;
		line-height: 1.55;
		color: var(--ink-muted);
	}
	.error-actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin-top: 6px;
	}
</style>
