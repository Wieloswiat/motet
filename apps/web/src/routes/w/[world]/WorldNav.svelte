<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import WorldNotifications from '#lib/inbox/WorldNotifications.svelte';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { at_motet_pilot_querydefs } from '@motet/lexicons';

	let {
		world,
		current
	}: {
		world: at_motet_pilot_querydefs.World;
		current:
			'Overview' | 'All scenes' | 'Characters' | 'Lore' | 'Members' | 'Manage' | 'Your settings';
	} = $props();

	const handle = $derived(worldHandle(world));
	const name = $derived(worldLabel(world));
	const mark = $derived(Array.from(name)[0]?.toUpperCase());
	const canJoin = $derived(world.joinPolicy === 'open' || world.joinPolicy === 'approval');
	const params = $derived({ world: encodeURIComponent(world.did) });

	const tabs = $derived([
		{ label: 'Overview', href: resolve('/w/[world]', params) },
		{ label: 'Play', href: resolve('/w/[world]/play', params) },
		{ label: 'Characters', href: resolve('/w/[world]/characters', params) },
		{ label: 'Lore', href: resolve('/w/[world]/lore', params) },
		{ label: 'Members', href: resolve('/w/[world]/members', params) },
		...(page.data.session ? [{ label: 'Manage', href: resolve('/w/[world]/manage', params) }] : [])
	]);

	const active = $derived(current === 'All scenes' ? 'Play' : current);

	function reveal(link: HTMLAnchorElement) {
		const strip = link.parentElement;

		// scrollIntoView can also move the reader away from the restored scene position.
		if (strip && strip.scrollWidth > strip.clientWidth) {
			strip.scrollLeft = link.offsetLeft - (strip.clientWidth - link.offsetWidth) / 2;
		}
	}
</script>

{#snippet navigation()}
	<nav class="m-tabs__root" aria-label="World">
		{#each tabs as tab (tab.label)}
			<a
				class="m-tabs__tab"
				{@attach tab.label === active ? reveal : undefined}
				href={tab.href}
				aria-current={tab.label === active ? 'page' : undefined}
			>
				{tab.label}
			</a>
		{/each}
	</nav>
	<a
		class="m-icon-button m-icon-button--variant_standard"
		aria-label="Your settings in this World"
		title="Your settings in this World"
		href={resolve('/w/[world]/settings', params)}
		aria-current={current === 'Your settings' ? 'page' : undefined}
	>
		<span class="m-icon" aria-hidden="true">tune</span>
	</a>
{/snippet}

{#if current === 'Overview'}
	<header class="m-masthead__root m-masthead__root--size_full">
		<div class="m-masthead__identity m-masthead__identity--size_full">
			<span class="m-avatar m-avatar--kind_world m-masthead__mark logo" aria-hidden="true"
				>{mark}</span
			>
			<div class="m-masthead__titles m-masthead__titles--size_full">
				<h1 class="m-masthead__title m-masthead__title--size_full" dir="auto">{name}</h1>
				<div class="m-masthead__byline">
					{#if handle}<bdi>@{handle}</bdi>{/if}
					<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
					{#if world.joinPolicy === 'invite'}
						<span class="m-meta"
							><span class="m-icon" aria-hidden="true">mail</span>Invite only</span
						>
					{:else if canJoin}
						<span class="m-meta"
							><span class="m-icon" aria-hidden="true">how_to_reg</span>{world.joinPolicy ===
							'approval'
								? 'By application'
								: 'Open membership'}</span
						>
					{/if}
					{#if world.config?.language}
						<span class="m-meta"
							><span class="m-icon" aria-hidden="true">translate</span><bdi
								>{languages.find((entry) => entry.code === world.config?.language)?.name ??
									world.config.language}</bdi
							></span
						>
					{/if}
					<details><summary>World ID</summary><bdi>{world.did}</bdi></details>
				</div>
			</div>
		</div>
		<div class="m-masthead__nav links">
			<div class="bar">{@render navigation()}</div>
			{#if page.data.session || canJoin}
				<div class="actions">
					{#if page.data.session}
						<WorldNotifications world={world.did} did={page.data.session.did} compact />
					{/if}
					{#if canJoin}
						<a
							class="m-button m-button--variant_filled m-button--size_sm"
							href={resolve('/w/[world]/apply', params)}
						>
							<span class="m-icon" aria-hidden="true">person_add</span>{world.joinPolicy === 'open'
								? 'Join World'
								: 'Apply to join'}
						</a>
					{/if}
				</div>
			{/if}
		</div>
	</header>
{:else}
	<header class="m-masthead__root m-masthead__root--size_slim bar slim">
		<a class="identity" href={resolve('/w/[world]', params)}>
			<span class="m-avatar m-avatar--kind_world logo" aria-hidden="true">{mark}</span>
			<span class="m-masthead__title" dir="auto">{name}</span>
		</a>
		{@render navigation()}
	</header>
{/if}

<style>
	header {
		overflow-wrap: anywhere;
	}
	summary {
		cursor: pointer;
	}
	details bdi {
		user-select: all;
	}
	.logo {
		--avatar-size: 32px;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
	}
	.m-masthead__mark {
		--avatar-size: 72px;
		margin: 0;
		font-size: calc(32px * var(--display-adjust, 1));
	}
	.links,
	.actions,
	.bar,
	.identity {
		display: flex;
		align-items: center;
	}
	.links,
	.actions {
		flex-wrap: wrap;
		gap: 8px;
	}
	.actions {
		padding-inline: 12px;
	}
	.bar {
		box-shadow: inset 0 -1px 0 var(--line);
		gap: 0 12px;
		min-width: 0;
		flex: 1 1 auto;
	}
	.identity {
		gap: 10px;
		min-height: 52px;
		color: var(--ink);
		text-decoration: none;
	}
	.identity .m-masthead__title {
		max-width: 240px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-size: calc(19px * var(--display-adjust, 1));
		line-height: 1.3;
	}
	nav {
		position: relative;
		min-width: 0;
		flex: 1 1 auto;
		box-shadow: none;
		align-self: flex-end;
	}
	.m-meta {
		min-width: 0;
		white-space: normal;
	}
	@media (max-width: 720px) {
		.slim {
			margin-inline: -8px;
		}
		.identity:not(:focus-visible) {
			position: absolute;
			width: 1px;
			height: 1px;
			min-height: 0;
			overflow: hidden;
			clip-path: inset(50%);
		}
		.bar {
			gap: 4px;
		}
		nav a {
			padding-inline: 8px;
			min-height: 48px;
		}
		.m-masthead__mark {
			--avatar-size: 56px;
		}
	}
</style>
