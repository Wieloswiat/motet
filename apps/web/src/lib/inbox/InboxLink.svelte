<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { messages } from './client.js';
	import { onAccountLeave } from './resource.svelte.js';

	let { did }: { did: string } = $props();
	const current = $derived(page.route.id === '/inbox');
	let count = $state(0);

	$effect(() => {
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
			if (!(event instanceof CustomEvent) || event.detail?.actor !== actor) return;

			if (event.detail.counts) {
				clear();
				count = event.detail.counts.needs;
			} else void refresh();
		}

		if (!current) void refresh();
		window.addEventListener('motet:inbox', changed);
		const leave = onAccountLeave(clear);

		return () => {
			leave();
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
