<script lang="ts">
	import { onMount } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { memberCharacters, type CastChoice, type MemberRole } from './characters.js';

	let {
		actor,
		world,
		disabled,
		start,
		selected,
		retained,
		onArchive,
		onselect,
		onfailure,
		oncreate
	}: {
		actor: string;
		world: string;
		disabled: boolean;
		start?: string;
		selected?: CastChoice[];
		retained?: MemberRole[];
		onArchive?: () => void;
		onselect: (entry: CastChoice) => void;
		onfailure?: (issue: string, renew: boolean, error?: XrpcError) => void;
		oncreate?: (fields?: defs.Field[]) => void;
	} = $props();

	let page = $state.raw<Awaited<ReturnType<typeof memberCharacters>>>();
	let busy = $state(false);
	let renew = $state(false);
	let issue = $state('');
	const requests = new AbortController();
	let after = $state<string>();
	let query = $state('');
	let mine = $state(false);
	const filter = $derived(query.trim().normalize().toLowerCase());

	const matches = $derived(
		page?.entries.filter(
			({ author, name }) =>
				(!mine || author === actor) &&
				(name.normalize().toLowerCase().includes(filter) || author.includes(filter))
		) ?? []
	);

	async function load(cursor?: string) {
		if (busy || disabled) return;
		busy = true;
		page = undefined;
		after = cursor;
		renew = false;
		issue = '';

		try {
			const result = await memberCharacters(
				{ action: 'list', world, actor, cursor },
				requests.signal
			);

			if (requests.signal.aborted) return;

			if (result.archived && onArchive) onArchive();
			else page = result;
		} catch (error) {
			if (requests.signal.aborted) return;
			renew = error instanceof XrpcError && error.error === 'OAuthSessionRequired';
			issue = renew
				? 'Update your permissions to view characters.'
				: 'Couldn’t load characters. Check your World access and try again.';
			onfailure?.(issue, renew, error instanceof XrpcError ? error : undefined);
		} finally {
			if (!requests.signal.aborted) busy = false;
		}
	}

	onMount(() => {
		void load(start);

		return () => requests.abort();
	});
</script>

<div class="directory" aria-busy={busy}>
	{#if page}
		{#if page.archived}
			<p>This World is archived.</p>
		{:else if oncreate}
			<button
				class="m-button m-button--variant_filled"
				type="button"
				{disabled}
				onclick={() => oncreate?.(page?.sheetFields)}
			>
				<span class="m-icon" aria-hidden="true">add</span>New character
			</button>
		{/if}
		{#if page.entries.length || after || page.cursor}
			<div class="toolbar">
				<div class="m-input__root">
					<span class="m-input__addon" data-side="start"
						><span class="m-icon" aria-hidden="true">search</span></span
					>
					<input
						class="m-input__control"
						type="search"
						aria-label="Find a character on this page"
						placeholder="Name or player DID"
						bind:value={query}
						maxlength="640"
						autocomplete="off"
						spellcheck="false"
						{disabled}
						onkeydown={(event) => {
							// The picker lives inside the scene form. Filtering must not stage it.
							if (event.key === 'Enter' && !event.isComposing) event.preventDefault();
						}}
					/>
				</div>
				<div class="m-segmented__root" role="group" aria-label="Show characters">
					{#each [false, true] as yours (yours)}
						<button
							class="m-segmented__item"
							type="button"
							{disabled}
							aria-pressed={mine === yours}
							onclick={() => (mine = yours)}>{yours ? 'Yours' : 'Everyone'}</button
						>
					{/each}
				</div>
			</div>
		{/if}
		{#each matches as entry (entry.id)}
			{@const previous = selected?.find(({ id }) => id === entry.id)}
			{@const kept = retained?.some(({ id }) => id === entry.id)}
			{@const chosen = kept || previous?.revision === entry.revision}
			<button
				type="button"
				class="m-page__navItem row"
				disabled={disabled || chosen || (!!selected && !!page.archived)}
				onclick={() =>
					onselect({
						id: entry.id,
						revision: entry.revision,
						author: entry.author,
						name: entry.name,
						cursor: after
					})}
			>
				<span>
					<strong><bdi>{entry.name}</bdi></strong>
					<small
						><bdi>{entry.author === actor ? 'You' : entry.author}</bdi>
						{#if kept}
							· Assigned{:else if previous}{chosen
								? ' · Selected'
								: ' · Use updated character'}{/if}
					</small>
				</span>
				<span class="m-icon" aria-hidden="true"
					>{selected ? (chosen ? 'check' : 'add') : 'chevron_right'}</span
				>
			</button>
		{:else}
			<p role="status">
				{page.entries.length
					? 'No matches on this page.'
					: page.cursor || after
						? 'No characters on this page.'
						: 'No characters here yet.'}
			</p>
		{/each}
		{#if after}
			<button
				class="m-button m-button--variant_text"
				type="button"
				{disabled}
				onclick={() => load()}>First page</button
			>
		{/if}
		{#if page.cursor}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				{disabled}
				onclick={() => load(page?.cursor)}>More characters</button
			>
		{/if}
	{:else if busy}
		<p role="status">Checking characters…</p>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if renew}<RenewSession {actor} {disabled} />{/if}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		disabled={disabled || busy}
		onclick={() => load()}
	>
		Refresh characters
	</button>
</div>

<style>
	.directory {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		width: 100%;
		justify-items: start;
		gap: 8px;
	}
	.toolbar {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 12px;
		width: 100%;
	}
	.m-input__root {
		flex: 1 1 200px;
		min-width: 0;
	}
	.m-segmented__item[aria-pressed='true'] {
		background-color: var(--surface-raised);
		color: var(--ink);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: 12px;
		align-items: center;
		width: 100%;
		overflow-wrap: anywhere;
		text-align: start;
		border-bottom: 1px solid var(--line);
		padding-block: 12px;
		white-space: normal;
		height: auto;
	}
	strong {
		display: block;
		font-size: 17px;
	}
	small {
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
</style>
