<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import { at_motet_pilot_getworld as getWorld } from '@motet/lexicons';
	import { query, XrpcError } from '#lib/api.js';
	import WorldId from '#lib/components/WorldId.svelte';
	import { validWorldHandle } from '#lib/motet/world-name.js';
	import type { PublicWorld } from './receipt.js';

	let {
		world,
		ready = true,
		nextSteps = false
	}: { world: PublicWorld; ready?: boolean; nextSteps?: boolean } = $props();

	const params = $derived({ world: encodeURIComponent(world.did) });
	let projected = $state.raw<getWorld.GetWorldOutput>();
	const visible = $derived(projected?.did === world.did);
	let checking = $state(false);
	let issue = $state('');
	let timer: number;
	const controller = new AbortController();

	onMount(() => {
		void check();

		return () => {
			controller.abort();
			window.clearTimeout(timer);
		};
	});

	async function projectedWorld(actor: string) {
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(4000)]);

		try {
			return await query<getWorld.GetWorldOutput>(
				(input, init) => fetch(input, { ...init, signal }),
				getWorld.GetWorldNsid,
				{ actor }
			);
		} catch (error) {
			if (error instanceof XrpcError && error.status === 404) return null;

			throw error;
		}
	}

	async function check(retry = 0): Promise<void> {
		if (checking) return;

		window.clearTimeout(timer);
		checking = true;

		try {
			// The DID can be ready before the handle. Never follow a reassigned handle.
			let page = await projectedWorld(world.did);

			if (page === null && validWorldHandle(world.handle))
				page = await projectedWorld(world.handle);

			if (controller.signal.aborted) return;

			if (page !== null) {
				projected = page;

				if (!visible) issue = 'The page belongs to a different World. Check again later.';

				return;
			}

			if (retry < 12) {
				issue =
					'Your World exists. Its page is still being published. We’ll check again automatically.';
				timer = window.setTimeout(() => check(retry + 1), Math.min(1000 * 2 ** retry, 12000));
			} else {
				issue =
					'Publishing is taking longer than usual. Automatic checks stopped. Check again later.';
			}
		} catch {
			if (!controller.signal.aborted) issue = 'Your World exists, but we couldn’t check its page.';
		} finally {
			checking = false;
		}
	}
</script>

<div class="receipt">
	<div>
		{#if validWorldHandle(world.handle)}<strong>@{world.handle}</strong>{/if}
		<WorldId did={world.did} />
	</div>
	{#if visible && ready}
		<a class="m-button m-button--variant_filled" href={resolve('/w/[world]', params)}>Go to World</a
		>
	{:else if !visible && issue}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			disabled={checking}
			onclick={() => check()}>Check again</button
		>
	{/if}
</div>
{#if !visible}
	<p class="cw-note" role="status">
		{issue || 'Checking when you can open the World…'}
	</p>
{/if}

{#if nextSteps && visible && ready && !projected?.config?.archived}
	<nav aria-label="Next steps">
		<h2 class="cw-h">Before anyone plays</h2>
		<a href={resolve('/w/[world]/play/new', params)}
			><span class="m-icon" aria-hidden="true">location_on</span>Open your first scene</a
		>
		<a href={resolve('/w/[world]/manage', params)}
			><span class="m-icon" aria-hidden="true">gavel</span>Manage rules and recruiting</a
		>
		<a href={resolve('/w/[world]/characters/new', params)}
			><span class="m-icon" aria-hidden="true">person_add</span>Create a character</a
		>
		<a href={resolve('/w/[world]/members', params)}
			><span class="m-icon" aria-hidden="true">group_add</span>Invite players</a
		>
	</nav>
{/if}

<style>
	nav {
		display: grid;
	}
	h2 {
		padding-bottom: 8px;
	}
	nav a {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 12px 0;
		border-top: 1px solid var(--line);
		font-weight: 600;
		color: var(--accent-ink);
	}
	nav a:hover {
		text-decoration: underline;
	}
	.receipt {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 16px;
		overflow-wrap: anywhere;
	}
	.receipt > div {
		display: flex;
		align-items: center;
		gap: 4px 12px;
		flex-wrap: wrap;
	}
</style>
