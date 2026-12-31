<script lang="ts">
	import { resolve } from '$app/paths';
	import { sceneRoute } from '../../routes/HomeCard.svelte';
	import { messages, postKind } from './client.js';
	import { resource } from './resource.svelte.js';

	let { actor }: { actor: string } = $props();

	const inbox = resource(
		() => actor,
		(reader, signal) => messages(reader, signal, 'needsUnread', undefined, 3)
	);
</script>

{#if inbox.issue || inbox.data?.counts.needs}
	<section class="m-page__panel" aria-labelledby="needs-heading">
		<header>
			<h2 id="needs-heading">Needs you</h2>
			{#if inbox.data}<span class="m-count">{inbox.data.counts.needs} unread</span>{/if}
			<a
				class="m-button m-button--variant_text m-button--size_sm"
				data-sveltekit-preload-data="false"
				href={resolve('/inbox')}>Open Inbox</a
			>
		</header>
		{#if inbox.issue}
			<div role="status">
				Couldn’t check your public posts.
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => inbox.refresh()}>Recheck</button
				>
			</div>
		{:else if inbox.data}
			{#each inbox.data.items as item (item.id)}
				{@const kind = postKind(item)}
				<a
					class="m-inbox-item__root"
					data-sveltekit-preload-data="false"
					href={resolve(...sceneRoute(item.world, item.scene, item))}
				>
					<span class="m-icon" aria-hidden="true">{kind.icon}</span>
					<span class="m-inbox-item__main">
						<span class="m-inbox-item__kind"
							>{kind.label} <bdi class="m-inbox-item__in">{item.worldName}</bdi></span
						>
						<bdi class="m-inbox-item__title m-inbox-item__title--unread_true">{item.title}</bdi>
					</span>
				</a>
			{/each}
		{/if}
	</section>
{/if}

<style>
	section {
		min-width: 0;
		padding: 0.75rem 1rem;
		color: var(--ink-muted);
		font: 400 0.875rem/1.45 var(--font-ui);
	}
	header {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 0.5rem;
	}
	h2 {
		margin: 0;
		font: 600 0.9375rem/1.4 var(--font-ui);
		color: var(--ink);
	}
	header a {
		margin-inline-start: auto;
	}
	.m-inbox-item__root {
		grid-template-columns: auto minmax(0, 1fr);
		align-items: center;
		gap: 0.625rem;
		padding: 0.5rem;
		margin-inline: -0.5rem;
		border-radius: var(--radius-md);
		box-shadow: none;
		overflow-wrap: anywhere;
	}
	.m-icon {
		color: var(--accent-ink);
	}
</style>
