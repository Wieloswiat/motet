<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import WorldId from '#lib/components/WorldId.svelte';
	import WorldNotifications from '#lib/inbox/WorldNotifications.svelte';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { at_motet_pilot_querydefs } from '@motet/lexicons';

	let {
		world,
		archived: observedArchive,
		current
	}: {
		world: at_motet_pilot_querydefs.World;
		archived?: boolean;
		current:
			| 'Overview'
			| 'All scenes'
			| 'Characters'
			| 'Lore'
			| 'Campaign'
			| 'Members'
			| 'Manage'
			| 'Your settings';
	} = $props();

	const handle = $derived(worldHandle(world));
	const name = $derived(worldLabel(world));
	const mark = $derived(Array.from(name)[0]?.toUpperCase());

	// Manage supplies a live status only after verifying ownership. The public page can lag a reopen.
	const owner = $derived(current === 'Manage' && observedArchive !== undefined);
	const archived = $derived(observedArchive ?? world.config?.archived);

	const hasIntake = $derived(
		!owner && (world.joinPolicy === 'open' || world.joinPolicy === 'approval')
	);

	const params = $derived({ world: encodeURIComponent(world.did) });

	const tabs = $derived([
		{ label: 'Overview', href: resolve('/w/[world]', params) },
		{ label: 'Play', href: resolve('/w/[world]/play', params) },
		{ label: 'Characters', href: resolve('/w/[world]/characters', params) },
		{ label: 'Lore', href: resolve('/w/[world]/lore', params) },
		...(page.data.session
			? [{ label: 'Campaign', href: resolve('/w/[world]/campaign', params) }]
			: []),
		{ label: 'Members', href: resolve('/w/[world]/members', params) },
		...(page.data.session ? [{ label: 'Manage', href: resolve('/w/[world]/manage', params) }] : [])
	]);

	const active = $derived(current === 'All scenes' ? 'Play' : current);

	function reveal(link: HTMLAnchorElement) {
		const strip = link.parentElement;

		// scrollIntoView can also move the reader away from the restored scene position.
		if (strip && link.offsetLeft + link.offsetWidth > strip.clientWidth) {
			strip.scrollLeft = link.offsetLeft + link.offsetWidth - strip.clientWidth;
		}
	}
</script>

<header class="m-masthead__root">
	<div class="identity">
		<span class="m-avatar m-avatar--kind_world logo" aria-hidden="true">{mark}</span>
		<div class="titles">
			{#if current === 'Overview'}
				<h1 class="m-masthead__title" dir="auto">{name}</h1>
			{:else}
				<a class="m-masthead__title" dir="auto" href={resolve('/w/[world]', params)}>{name}</a>
			{/if}
			<div class="m-masthead__byline">
				{#if handle}<bdi>@{handle}</bdi>{/if}
				<WorldId did={world.did} />
				{#if archived}
					<span class="m-meta"
						><span class="m-icon m-icon--sm" aria-hidden="true">archive</span><span>Archived</span
						></span
					>
				{/if}
			</div>
		</div>
		{#if page.data.session || hasIntake}
			<div class="actions">
				{#if page.data.session}
					<WorldNotifications world={world.did} did={page.data.session.did} compact />
				{/if}
				{#if archived && hasIntake}
					<a
						class="m-button m-button--variant_text m-button--size_sm"
						href={resolve('/w/[world]/apply', params)}>Application status</a
					>
				{:else if hasIntake}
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
	<div class="bar">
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
	</div>
	{#if current === 'Overview'}
		<div class="facts">
			<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
			{#if !archived && world.joinPolicy === 'invite'}
				<span class="m-meta"><span class="m-icon" aria-hidden="true">mail</span>Invite only</span>
			{:else if !archived && hasIntake}
				<span class="m-meta"
					><span class="m-icon" aria-hidden="true">how_to_reg</span>{world.joinPolicy === 'approval'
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
		</div>
	{/if}
</header>

<style>
	header {
		overflow-wrap: anywhere;
	}
	.identity,
	.bar,
	.facts,
	.actions {
		display: flex;
		align-items: center;
	}
	.identity {
		gap: 16px;
		padding-block: 12px;
	}
	.logo {
		--avatar-size: 56px;
		font: var(--display-weight) 26px/1 var(--font-display);
	}
	.titles {
		min-width: 0;
		flex: 1;
	}
	.m-masthead__title {
		display: block;
		width: fit-content;
		font-size: calc(clamp(24px, 3vw, 32px) * var(--display-adjust, 1));
		text-decoration: none;
	}
	a.m-masthead__title:hover {
		text-decoration: underline;
	}
	.m-masthead__byline {
		margin-top: 2px;
		gap: 0 14px;
	}
	.actions {
		gap: 8px;
		flex-wrap: wrap;
	}
	.bar {
		margin-inline-start: -12px;
		box-shadow: inset 0 -1px 0 var(--line);
		gap: 12px;
	}
	nav {
		position: relative;
		min-width: 0;
		flex: 1;
		box-shadow: none;
	}
	.facts {
		gap: 8px 18px;
		margin-top: 16px;
		flex-wrap: wrap;
		color: var(--ink-muted);
		font: var(--text-ui-body);
	}
	.m-meta {
		min-width: 0;
		white-space: normal;
	}
	@media (max-width: 720px) {
		.identity {
			flex-wrap: wrap;
			gap: 8px 12px;
			padding-block: 8px;
		}
		.titles {
			flex-basis: calc(100% - 60px);
		}
		.logo {
			--avatar-size: 44px;
			font-size: 21px;
		}
		.actions {
			margin-inline-start: -8px;
		}
		.bar {
			margin-inline: -8px;
			gap: 4px;
		}
		nav a {
			padding-inline: 8px;
			min-height: 48px;
		}
	}
</style>
