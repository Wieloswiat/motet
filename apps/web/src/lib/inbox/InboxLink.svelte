<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { messages } from './client.js';
	import { onAccountLeave, onSafetyChange } from './resource.svelte.js';

	let { did }: { did: string } = $props();
	const current = $derived(page.route.id === '/inbox');
	let count = $state(0);
	let left = $state(false);

	// The layout survives a switch back to this player. Only the guard can
	// restart the badge, not a safety broadcast or a change of route.
	onMount(() => {
		const leave = onAccountLeave(() => {
			left = true;
		});

		const unsubscribe = subscribeAccounts(([active]) => {
			if (active?.did === did) left = false;
		});

		return () => {
			unsubscribe();
			leave();
		};
	});

	$effect(() => {
		if (left) return;
		const actor = did;
		let pending: AbortController | undefined;

		function clear() {
			pending?.abort();
			count = 0;
		}

		async function refresh() {
			clear();
			pending = new AbortController();
			const { signal } = pending;

			try {
				const { counts } = await messages(actor, signal, 'needs', undefined, 1);

				if (!signal.aborted) count = counts.needs;
			} catch {
				// The Inbox itself provides errors and a retry. The link still works.
				if (!signal.aborted) count = 0;
			}
		}

		function changed(event: Event) {
			if (left || !(event instanceof CustomEvent) || event.detail?.actor !== actor) return;

			if (event.detail.counts) {
				clear();
				count = event.detail.counts.needs;
			} else void refresh();
		}

		if (!current) void refresh();
		window.addEventListener('motet:inbox', changed);

		const stop = onSafetyChange(() => {
			// On the Inbox page the feed supplies fresh counts with its rows.
			if (left || current) clear();
			else void refresh();
		});

		return () => {
			clear();
			stop();
			window.removeEventListener('motet:inbox', changed);
		};
	});
</script>

<a
	class="m-icon-button m-icon-button--variant_standard"
	href={resolve('/inbox')}
	aria-label={count ? `Inbox, ${count} unread ${count === 1 ? 'reply' : 'replies'}` : 'Inbox'}
	aria-current={current ? 'page' : undefined}
>
	<span class="m-icon" aria-hidden="true">inbox</span>
	{#if count}<span class="m-icon-button__count" aria-hidden="true"
			>{count > 99 ? '99+' : count}</span
		>{/if}
</a>

<style>
	a {
		text-decoration: none;
	}
</style>
