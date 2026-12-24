<script lang="ts" generics="Item">
	import type { Snippet } from 'svelte';
	import { clearOnLeave, filters, type Filters } from './api.js';
	import { safetyUpdates, setReaderFilters } from './reading.js';

	let {
		actor,
		page,
		items,
		onfailure,
		children
	}: {
		actor?: string;
		page?: object | null;
		items?: Item[];
		onfailure?: () => void;
		children: Snippet<[Item[] | undefined, Filters | undefined]>;
	} = $props();

	let failed = $state(false);
	let refresh = $state(0);
	const scope = $derived({ actor, refresh, page });
	const query = $derived({ scope, items });
	let saved = $state.raw<{ query: typeof query; filters: Filters }>();

	// Keep the checked list on screen while loading more. A new page, account or
	// safety change invalidates even those rows, before any effects run.
	const current = $derived(saved?.query.scope === scope ? saved : undefined);

	const signal = clearOnLeave(() => {
		saved = undefined;
		failed = true;
	});

	setReaderFilters(() => (!actor ? null : current?.filters));

	$effect(() => {
		const check = query;
		const viewer = check.scope.actor;

		if (!viewer || signal.aborted) return;
		failed = false;
		const controller = new AbortController();
		const request = AbortSignal.any([controller.signal, signal]);
		const invalidate = () => refresh++;
		window.addEventListener('motet:safety-changed', invalidate, { signal: request });
		safetyUpdates().addEventListener('message', invalidate, { signal: request });
		void filters({ actor: viewer, action: 'get' }, request)
			.then((result) => {
				if (!request.aborted && check === query) saved = { query: check, filters: result };
			})
			.catch(() => {
				if (request.aborted || check !== query) return;
				saved = undefined;
				failed = true;
				onfailure?.();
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
{:else if actor && !current}
	<p aria-live="polite">Checking safety settings…</p>
{/if}
{@render children(actor ? current?.query.items : items, current?.filters)}
