<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { at_motet_pilot_querydefs } from '@motet/lexicons';

	let {
		world,
		current
	}: { world: at_motet_pilot_querydefs.World; current: 'Overview' | 'All scenes' | 'Members' } =
		$props();

	const handle = $derived(worldHandle(world));
	const params = $derived({ world: encodeURIComponent(world.did) });
</script>

<header class="m-masthead__root">
	<svelte:element this={current === 'Overview' ? 'h1' : 'p'} class="m-masthead__title" dir="auto"
		>{worldLabel(world)}</svelte:element
	>
	<div class="m-masthead__byline">
		{#if handle}<bdi>@{handle}</bdi>{/if}
		<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
		<details><summary>World ID</summary><bdi>{world.did}</bdi></details>
	</div>
	<nav class="m-tabs__root" aria-label="World">
		<a
			class="m-tabs__tab"
			href={resolve('/w/[world]', params)}
			aria-current={current === 'Overview' ? 'page' : undefined}
		>
			<span class="m-icon" aria-hidden="true">explore</span>Overview
		</a>
		<a
			class="m-tabs__tab"
			href={resolve('/w/[world]/play', params)}
			aria-current={current === 'All scenes' ? 'page' : undefined}
		>
			<span class="m-icon" aria-hidden="true">forum</span>All scenes
		</a>
		<a
			class="m-tabs__tab"
			href={resolve('/w/[world]/members', params)}
			aria-current={current === 'Members' ? 'page' : undefined}
		>
			<span class="m-icon" aria-hidden="true">groups</span>Members
		</a>
	</nav>
</header>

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
	nav {
		margin-top: 16px;
	}
	@media (max-width: 465px) {
		nav .m-icon {
			display: none;
		}
		nav a {
			padding-inline: 8px;
		}
	}
</style>
