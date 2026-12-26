<script lang="ts">
	import { resolve } from '$app/paths';
	import { at_motet_pilot_editlore as api, type at_motet_pilot_getlore } from '@motet/lexicons';
	import { onMount } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import PageTree from './PageTree.svelte';
	import Reader from './Reader.svelte';
	import { pageLimit } from './pages.js';

	let {
		world,
		actor,
		lore,
		q,
		parent,
		version,
		create
	}: {
		world: string;
		actor?: string;
		lore: at_motet_pilot_getlore.GetLoreOutput;
		q?: string;
		parent?: string;
		version?: string;
		create: boolean;
	} = $props();

	const params = $derived({ world: encodeURIComponent(world) });
	let canEdit = $state(false);
	let issue = $state('');
	let renew = $state(false);
	let checking = $state(true);
	const count = $derived(lore.pages.filter((p) => p.matches).length);
	const requests = new AbortController();

	onMount(() => {
		if (actor) void check(actor);

		return () => requests.abort();
	});

	async function check(account: string) {
		checking = true;
		issue = '';

		try {
			const result = await procedure<api.EditLoreInput, api.EditLoreOutput>(
				api.EditLoreNsid,
				{ world, actor: account, action: 'status' },
				AbortSignal.any([requests.signal, AbortSignal.timeout(15000)]),
				account
			);

			if (!requests.signal.aborted) canEdit = result.canEdit === true;
		} catch (error) {
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') renew = true;
			else if (code !== 'Forbidden') issue = 'Couldn’t check editing access.';
		} finally {
			checking = false;
		}
	}
</script>

<div class="library">
	<nav aria-label="Lore pages">
		<form role="search" method="get" action={resolve('/w/[world]/lore', params)}>
			<div class="m-input__root">
				<button class="m-input__addon" data-side="start" type="submit" aria-label="Search lore"
					><span class="m-icon" aria-hidden="true">search</span></button
				>
				<input
					class="m-input__control"
					type="search"
					name="q"
					placeholder="Search lore"
					aria-label="Search lore"
					value={q ?? ''}
					maxlength="240"
				/>
			</div>
		</form>
		{#if q}
			<div class="results">
				<span>{count} {count === 1 ? 'match' : 'matches'}</span><a
					href={resolve('/w/[world]/lore', params)}>Clear</a
				>
			</div>
		{/if}
		{#key q}
			<PageTree {world} {q} pages={lore.pages} active={create ? parent : lore.current?.page} />
		{/key}
		{#if actor && canEdit && !create && lore.pages.length < pageLimit}
			<a
				class="m-button m-button--variant_outline m-button--size_sm"
				href={resolve('/w/[world]/lore?new#article', params)}
				><span class="m-icon" aria-hidden="true">add</span>New page</a
			>
		{:else if actor && renew}
			<RenewSession {actor} />
		{:else if actor && issue}
			<p role="status">{issue}</p>
			<button
				type="button"
				class="m-button m-button--variant_text"
				onclick={() => actor && check(actor)}>Retry</button
			>
		{/if}
	</nav>
	<!-- A projection refresh must not restart an editor or replace a pending retry. -->
	{#key JSON.stringify([create, create ? parent : lore.current?.page, version, q])}
		<Reader {world} {actor} {lore} {canEdit} {create} {parent} pinned={!!version} {checking} />
	{/key}
</div>

<style>
	.library {
		display: flex;
		flex-wrap: wrap;
		gap: 28px;
		align-items: flex-start;
		overflow-wrap: anywhere;
	}
	nav {
		flex: 1 1 200px;
		min-width: 0;
		max-width: 100%;
		display: flex;
		flex-direction: column;
		gap: 12px;
	}
	button {
		cursor: pointer;
		pointer-events: auto;
	}
	.results {
		display: flex;
		justify-content: space-between;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	@media (min-width: 1050px) {
		nav {
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
	@media (max-width: 740px) {
		nav {
			flex-basis: 100%;
		}
	}
</style>
