<script lang="ts">
	import type { Snippet } from 'svelte';
	import { clearOnLeave, filters, type Filters } from './api.js';
	import { setReaderFilters } from './reading.js';

	let { actor, children }: { actor?: string; children: Snippet } = $props();
	let saved = $state.raw<{ actor: string; filters: Filters }>();
	let failed = $state(false);
	let refresh = $state(0);
	const query = $derived({ actor, refresh });

	const signal = clearOnLeave(() => {
		saved = undefined;
		failed = true;
	});

	setReaderFilters(() => (!actor ? null : saved?.actor === actor ? saved.filters : undefined));

	$effect(() => {
		const viewer = query.actor;
		saved = undefined;
		failed = false;

		if (!viewer || signal.aborted) return;
		const controller = new AbortController();
		const request = AbortSignal.any([controller.signal, signal]);
		window.addEventListener('motet:safety-changed', () => refresh++, { signal: request });
		void filters({ actor: viewer, action: 'get' }, request)
			.then((result) => {
				if (!request.aborted) saved = { actor: viewer, filters: result };
			})
			.catch(() => {
				if (!request.aborted) failed = true;
			});

		return () => controller.abort();
	});
</script>

{#if actor && failed}
	<p role="alert">
		{#if signal.aborted}
			Reload to check your account.
		{:else}
			Couldn’t load your safety settings. Filtered content stays closed.
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={() => refresh++}>Try again</button
			>
		{/if}
	</p>
{:else if actor && !saved}
	<p aria-live="polite">Checking safety settings…</p>
{/if}
{@render children()}
