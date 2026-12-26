<script lang="ts">
	import { Menu } from '@ark-ui/svelte/menu';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { readRecentWorlds, watchHistory, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { worldLabel } from '#lib/motet/world-name.js';
	import { accountWorlds } from './world-switcher.js';

	let { actor, current }: { actor?: string; current?: defs.World } = $props();
	let open = $state(false);
	let visits = $state.raw<RecentWorld[]>([]);
	let yours = $state.raw<Awaited<ReturnType<typeof accountWorlds>>>();
	let failed = $state(false);
	const recent = $derived(visits.filter((entry) => !yours?.entries.has(entry.actor)));
	const name = $derived(current && worldLabel(current));

	$effect(() => {
		if (!open) return;
		const request = new AbortController();

		const stopHistory = watchHistory(() => {
			visits = readRecentWorlds();
		});

		if (actor) {
			void accountWorlds(actor, request.signal)
				.then((result) => {
					if (!request.signal.aborted) yours = result;
				})
				.catch(() => {
					if (!request.signal.aborted) failed = true;
				});
		}

		return onAccountLeave(() => {
			request.abort();
			stopHistory();
			visits = [];
			yours = undefined;
			failed = false;
			open = false;
		});
	});
</script>

{#snippet mark(label: string)}
	<span class="m-avatar m-avatar--kind_world m-avatar--size_sm" aria-hidden="true"
		>{label.match(/^./u)?.[0].toUpperCase()}</span
	>
{/snippet}

{#snippet destination(actor: string, label: string, note: string)}
	<Menu.Item value={actor} valueText={label}>
		{#snippet asChild(props)}
			<a
				{...props()}
				class="m-menu__item world"
				href={resolve('/w/[world]', { world: encodeURIComponent(actor) })}
				aria-current={actor === current?.did ? 'true' : undefined}
			>
				{@render mark(label)}
				<span class="identity"><bdi>{label}</bdi><small>{note}</small></span>
			</a>
		{/snippet}
	</Menu.Item>
{/snippet}

<span class="m-chrome__sep" aria-hidden="true"></span>
<Menu.Root
	bind:open
	lazyMount
	unmountOnExit
	loopFocus
	positioning={{ placement: 'bottom-start', gutter: 8 }}
>
	<Menu.Trigger
		class="m-chrome__world switch-world"
		aria-label={name ? `Current World: ${name}. Switch World` : 'Switch World'}
	>
		{#if name}{@render mark(name)}{:else}<span class="m-icon explore" aria-hidden="true"
				>explore</span
			>{/if}
		<span class="m-icon" aria-hidden="true">unfold_more</span>
	</Menu.Trigger>
	<Menu.Positioner>
		<Menu.Content
			class="m-menu__root world-menu"
			aria-label="Switch World"
			data-sveltekit-preload-data="false"
		>
			{#if actor}
				{#if yours?.entries.size}
					<div class="m-menu__label">Your Worlds</div>
					{#each yours.entries.values() as { world, notes } (world.did)}
						{@render destination(world.did, worldLabel(world), notes.join(' · '))}
					{/each}
				{/if}
				{#if yours?.more}
					<Menu.Item value="mine">
						{#snippet asChild(props)}
							<a {...props()} class="m-menu__item" href={resolve('/search?mine=1')}
								>All Worlds with your public posts</a
							>
						{/snippet}
					</Menu.Item>
				{/if}
				{#if failed || yours?.incomplete}
					<div class="m-menu__label" role="status">Couldn’t load all your Worlds.</div>
				{:else if !yours}
					<div class="m-menu__label" role="status">Loading your Worlds…</div>
				{/if}
			{/if}
			{#if recent.length}
				<div class="m-menu__label">Recent on this device</div>
				{#each recent as entry (entry.actor)}
					{@render destination(
						entry.actor,
						entry.name,
						entry.handle ? `@${entry.handle}` : entry.actor
					)}
				{/each}
			{/if}
			{#if recent.length || yours?.entries.size}<hr class="m-menu__separator" />{/if}
			<Menu.Item value="find">
				{#snippet asChild(props)}
					<a {...props()} class="m-menu__item" href={resolve('/search')}
						><span class="m-icon" aria-hidden="true">explore</span>Find a World</a
					>
				{/snippet}
			</Menu.Item>
			<Menu.Item value="start">
				{#snippet asChild(props)}
					<a {...props()} class="m-menu__item" href={resolve('/new-world')}
						><span class="m-icon" aria-hidden="true">add</span>Start a World</a
					>
				{/snippet}
			</Menu.Item>
		</Menu.Content>
	</Menu.Positioner>
</Menu.Root>

<style>
	:global(.switch-world) {
		min-width: 44px;
		height: 44px;
	}
	.explore {
		font-size: 22px;
	}
	:global(.world-menu) {
		width: min(300px, calc(100vw - 24px));
		max-height: calc(100dvh - var(--chrome-offset, 72px) - 16px);
		overflow-y: auto;
		overscroll-behavior: contain;
		background-color: var(--chrome-bg-solid);
	}
	a {
		min-height: 44px;
	}
	a[data-highlighted] {
		outline: 2px solid var(--focus);
		outline-offset: -2px;
	}
	.world {
		min-height: 48px;
	}
	.identity {
		display: grid;
		min-width: 0;
		overflow-wrap: anywhere;
		font-weight: 600;
	}
	small {
		font: 400 12.5px/16px var(--font-ui);
		color: var(--chrome-ink-muted);
	}
	@media (max-width: 360px) {
		:global(.switch-world) {
			padding-inline: 0;
			justify-content: center;
		}
	}
</style>
