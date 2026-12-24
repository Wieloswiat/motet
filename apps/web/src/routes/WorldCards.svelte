<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';

	let { worlds }: { worlds: defs.World[] } = $props();

	function hue(did: string): number {
		let value = 0;

		for (const letter of did) value = (value * 31 + letter.charCodeAt(0)) % 360;

		return value;
	}
</script>

<ul>
	{#each worlds as entry (entry.did)}
		{@const name = worldLabel(entry)}
		{@const handle = worldHandle(entry)}
		<li>
			<a
				href={resolve('/w/[world]', { world: encodeURIComponent(entry.did) })}
				style:--avatar-hue={hue(entry.did)}
			>
				<span class="cover" aria-hidden="true"></span>
				<span class="m-avatar m-avatar--kind_world m-avatar--size_md" aria-hidden="true">
					{#if !handle && !entry.displayName?.trim()}
						<span class="m-icon">public</span>
					{:else}
						{name.match(/^./u)?.[0].toUpperCase()}
					{/if}
				</span>
				<span class="name" dir="auto">{name}</span>
				{#if name !== handle}
					<bdi class="address">{handle ? `@${handle}` : entry.did}</bdi>
				{/if}
			</a>
		</li>
	{/each}
</ul>

<style>
	ul {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(240px, 100%), 1fr));
		gap: 16px;
		margin: 0;
		padding: 0;
		list-style: none;
	}
	a {
		display: flex;
		flex-direction: column;
		align-items: start;
		height: 100%;
		box-sizing: border-box;
		padding: 0 16px 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
		overflow: hidden;
		overflow-wrap: anywhere;
		color: var(--ink);
		background: var(--surface);
		text-decoration: none;
		box-shadow: var(--elevation-1), var(--edge-light);
		transition: box-shadow var(--dur-effects-fast) var(--ease-effects-fast);
	}
	a:hover {
		box-shadow: var(--elevation-2), var(--edge-light);
	}
	a:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.cover {
		align-self: stretch;
		margin-inline: -16px;
		height: 52px;
		background: linear-gradient(
			120deg,
			oklch(70% 0.1 var(--avatar-hue) / 0.45),
			var(--surface-quiet)
		);
	}
	.m-avatar {
		margin: -24px 0 10px;
		box-shadow: 0 0 0 3px var(--surface);
	}
	.name {
		font: var(--display-weight, 600) calc(21px * var(--display-adjust, 1)) / 1.15
			var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	.address {
		margin-top: 4px;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
</style>
