<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import { at_motet_pilot_getworld as getWorld } from '@motet/lexicons';
	import { query, XrpcError } from '#lib/api.js';
	import { validWorldHandle } from '#lib/motet/world-name.js';
	import type { PublicWorld } from './receipt.js';

	let { world }: { world: PublicWorld } = $props();
	let visible = $state(false);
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

	async function projectedDid(actor: string): Promise<string | null> {
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(4000)]);

		try {
			const result = await query<getWorld.GetWorldOutput>(
				(input, init) => fetch(input, { ...init, signal }),
				getWorld.GetWorldNsid,
				{ actor }
			);

			return result.did;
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
			let did = await projectedDid(world.did);

			if (did === null && validWorldHandle(world.handle)) did = await projectedDid(world.handle);

			if (controller.signal.aborted) return;

			if (did !== null) {
				visible = did === world.did;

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
		<details>
			<summary>World ID</summary>
			<code>{world.did}</code>
		</details>
	</div>
	{#if visible}
		<a
			class="m-button m-button--variant_filled"
			href={resolve('/w/[world]', { world: encodeURIComponent(world.did) })}>Go to World</a
		>
	{:else if issue}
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

<style>
	.receipt {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 16px;
		overflow-wrap: anywhere;
	}
	details {
		margin-top: 4px;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	summary {
		cursor: pointer;
	}
</style>
