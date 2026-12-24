<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldLabel } from '#lib/motet/world-name.js';
	import { accountLabel } from '#lib/components/accounts.js';
	import Applications from '#lib/world-management/Applications.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	const archived = $derived(data.world.config?.archived);

	const title = $derived(
		archived
			? `Application status · ${worldLabel(data.world)}`
			: `${data.world.joinPolicy === 'open' ? 'Join' : 'Apply to'} ${worldLabel(data.world)}`
	);
</script>

<svelte:head><title>{title} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<a
			class="m-button m-button--variant_text m-button--size_sm"
			href={resolve('/w/[world]', { world: encodeURIComponent(data.world.did) })}
			><span class="m-icon" aria-hidden="true">arrow_back</span>Overview</a
		>
		<h1 dir="auto">{title}</h1>
		{#if data.session}
			{#key `${data.world.did}/${data.session.did}`}
				<Applications
					world={data.world.did}
					{archived}
					actor={data.session.did}
					player={accountLabel(data.session)}
				/>
			{/key}
		{:else if !data.sessionUnavailable}
			<p>
				{archived
					? 'Sign in to check your application.'
					: 'Sign in to join or check your application.'}
			</p>
			<a
				class="m-button m-button--variant_filled"
				href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}>Sign in</a
			>
		{/if}
	</main>
</div>

<style>
	main {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
		padding-top: 28px;
		max-width: 820px;
		overflow-wrap: anywhere;
	}
	h1 {
		font: var(--display-weight) calc(32px * var(--display-adjust, 1))/1.15 var(--font-display);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
	}
	main > a {
		justify-self: start;
	}
</style>
