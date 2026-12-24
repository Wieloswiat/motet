<script lang="ts">
	import { resolve } from '$app/paths';
	import ThemeSwitch, { type ThemeName } from '#lib/components/ThemeSwitch.svelte';
	import { css } from '#styled/css';

	let theme: ThemeName = $state('light');

	const screens = [
		{ href: resolve('/design/shelves'), label: 'Home: shelves' },
		{ href: resolve('/design/board'), label: 'Home: notice board (alternative)' },
		{ href: resolve('/design/inbox'), label: 'Inbox' },
		{ href: resolve('/design/search'), label: 'Search' },
		{ href: resolve('/design/settings'), label: 'Settings' },
		{
			href: resolve('/design/profile/[handle]', { handle: 'aurelia.bsky.social' }),
			label: 'Profile: someone else'
		},
		{
			href: resolve('/design/profile/[handle]', { handle: 'iga.bsky.social' }),
			label: 'Profile: yours'
		},
		{ href: resolve('/design/w/gilded-reach/visitor'), label: 'World overview: visitor' },
		{ href: resolve('/design/w/gilded-reach/apply'), label: 'Apply and create a character' },
		{ href: resolve('/design/w/gilded-reach/characters'), label: 'Characters' },
		{
			href: resolve('/design/w/gilded-reach/characters/lady-maren'),
			label: 'Character sheet'
		},
		{ href: resolve('/design/w/gilded-reach/lore'), label: 'Lore' },
		{ href: resolve('/design/members'), label: 'Members' },
		{ href: resolve('/design/w/gilded-reach/settings'), label: 'Your settings in this World' },
		{ href: resolve('/design/w/gilded-reach/manage'), label: 'GM view and World settings' }
	];
</script>

<svelte:head>
	<title>Motet design</title>
</svelte:head>

<main
	id="main-content"
	tabindex="-1"
	data-theme={theme}
	class={css({
		minHeight: '[100dvh]',
		background: 'canvas',
		color: 'ink',
		fontFamily: 'ui',
		padding: '8',
		display: 'grid',
		alignContent: 'start',
		gap: '4'
	})}
>
	<h1 class={css({ fontFamily: 'display', color: 'accent.ink' })}>Motet</h1>
	<ThemeSwitch bind:value={theme} />
	<h2>Demo screens</h2>
	<p>These design studies show sample content and do not use the AppView.</p>
	<nav aria-label="Demo screens">
		<ul class={css({ display: 'grid', gap: '2', paddingInlineStart: '6' })}>
			{#each screens as screen (screen.href)}
				<li><a class={css({ color: 'accent.ink' })} href={screen.href}>{screen.label}</a></li>
			{/each}
		</ul>
	</nav>
</main>
