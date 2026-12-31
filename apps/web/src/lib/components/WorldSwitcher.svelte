<script lang="ts">
	import { Menu } from '@ark-ui/svelte/menu';
	import { resolve } from '$app/paths';
	import MemberActivity from '#lib/activity/MemberActivity.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { readRecentWorlds, watchHistory, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { worldLabel } from '#lib/motet/world-name.js';
	import { accountWorlds } from './world-switcher.js';

	let {
		actor,
		current,
		memberPlayEnabled = false
	}: { actor?: string; current?: defs.World; memberPlayEnabled?: boolean } = $props();

	let checking = $state<string>();
	let dialog = $state<HTMLDialogElement>();
	let open = $state(false);
	let visits = $state.raw<RecentWorld[]>([]);
	let yours = $state.raw<Awaited<ReturnType<typeof accountWorlds>>>();
	let failed = $state(false);
	const recent = $derived(visits.filter((entry) => !yours?.entries.has(entry.actor)));
	const name = $derived(current && worldLabel(current));

	$effect(() => {
		if (!checking || actor !== checking || !memberPlayEnabled || !dialog) return;
		dialog.showModal();

		return onAccountLeave(() => {
			dialog?.close();
			checking = undefined;
		});
	});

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

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) checking = undefined;
	}}
/>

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
	onSelect={({ value }) => {
		if (value === 'members' && actor && memberPlayEnabled && !document.hidden) checking = actor;
	}}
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
				{#if memberPlayEnabled}
					<Menu.Item value="members" class="m-menu__item">
						<span class="m-icon" aria-hidden="true">lock</span>Check private activity
					</Menu.Item>
				{/if}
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

{#if actor && checking === actor && memberPlayEnabled}
	<dialog
		bind:this={dialog}
		aria-label="Members-only Worlds"
		onclose={() => (checking = undefined)}
	>
		<div class="heading">
			Members-only Worlds
			<button
				class="m-icon-button m-icon-button--variant_standard"
				type="button"
				aria-label="Close"
				onclick={() => dialog?.close()}
			>
				<span class="m-icon" aria-hidden="true">close</span>
			</button>
		</div>
		<SafetyReader {actor}>
			<MemberActivity {actor} fromMenu />
		</SafetyReader>
	</dialog>
{/if}

<style>
	dialog {
		width: min(460px, calc(100vw - 24px));
		box-sizing: border-box;
		max-height: calc(100dvh - 32px);
		overflow-y: auto;
		overscroll-behavior: contain;
		margin: auto;
		padding: 12px;
		background: var(--surface-raised);
		color: var(--ink);
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		font: 600 16px/24px var(--font-ui);
	}
	dialog::backdrop {
		background: rgb(0 0 0 / 40%);
	}
	.heading {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 8px;
		margin-bottom: 8px;
	}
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
