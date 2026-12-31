<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { XrpcError } from '#lib/api.js';
	import { messages } from './client.js';
	import { activeReader, checkInboxAccount, onSafetyChange } from './resource.svelte.js';

	let { did }: { did: string } = $props();
	const current = $derived(page.route.id === '/inbox');
	let count = $state(0);
	const home = $derived(page.route.id === '/');
	const active = activeReader(() => did);

	$effect(() => {
		if (!active()) return;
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

				if (!signal.aborted && active() && actor === did) count = counts.needs;
			} catch (error) {
				// The Inbox itself provides errors and a retry. The link still works.
				if (signal.aborted || !active() || actor !== did) return;
				count = 0;

				if (error instanceof XrpcError) checkInboxAccount(error);
			}
		}

		function changed(event: Event) {
			if (!active() || !(event instanceof CustomEvent) || event.detail?.actor !== actor) return;

			if (event.detail.clear) clear();
			else if (event.detail.counts) {
				clear();
				count = event.detail.counts.needs;
			} else void refresh();
		}

		if (!current && !home) void refresh();
		window.addEventListener('motet:inbox', changed);

		const stop = onSafetyChange(() => {
			// On Home and Inbox the feed supplies fresh counts with its rows.
			if (!active() || current || home) clear();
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
	data-sveltekit-preload-data="false"
	href={resolve('/inbox')}
	aria-label={count
		? `Inbox, ${count} unread ${count === 1 ? 'reply or mention' : 'replies and mentions'}`
		: 'Inbox'}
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
