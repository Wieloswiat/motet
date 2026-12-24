<script lang="ts">
	import { page } from '$app/state';
	import { onDestroy, tick } from 'svelte';
	import { fullHandle, playerDid, playerIdentifier, players, type Player } from './players.js';

	let {
		actor,
		label,
		input = $bindable(''),
		did = $bindable(''),
		handle = $bindable(''),
		disabled = false
	}: {
		actor: string;
		label: string;
		input?: string;
		did?: string;
		handle?: string;
		disabled?: boolean;
	} = $props();

	const id = $props.id();
	const query = $derived(input.trim().replace(/^@/, ''));
	const identifier = $derived(playerIdentifier(input, page.data?.playerDomain));
	const prefix = $derived(/^[a-z0-9.-]{2,253}$/i.test(query));
	let field: HTMLInputElement;
	let matches = $state.raw<Player[]>([]);
	let active = $state(-1);
	let open = $state(false);
	let pending = $state('');
	let message = $state('');
	let request: AbortController | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;

	function cancel() {
		clearTimeout(timer);
		request?.abort();
		pending = '';
		active = -1;
		open = false;
		matches = [];
		message = '';
	}

	onDestroy(cancel);

	function edit(text: string) {
		cancel();
		input = text;
		handle = '';
		did = '';
		// A pasted DID already names one account. Never forward a private
		// roster entry to a third party to look up its display name.
		const value = text.trim();

		if (playerDid(value)) {
			did = value;
		} else if (prefix) {
			timer = setTimeout(() => void lookup('suggest'), 250);
		}
	}

	async function lookup(action: 'suggest' | 'bluesky' | 'resolve', hint?: Player) {
		cancel();
		const value = hint?.handle ?? (action === 'resolve' ? identifier : query);

		if (disabled || !value) return;

		if (hint) input = `@${hint.handle}`;
		const controller = new AbortController();
		request = controller;
		pending = action;

		try {
			const results = await players(actor, { action, query: value }, controller.signal);

			if (controller.signal.aborted || disabled) return;

			if (action === 'resolve') {
				const account = results[0];

				if (
					!account ||
					!account.did ||
					account.handle.toLowerCase() !== value.toLowerCase() ||
					(hint && hint.did !== account.did)
				) {
					message = 'This account has changed. Check the handle again.';

					return;
				}

				did = account.did;
				handle = account.handle;
				input = `@${handle}`;
			} else {
				matches = results;
				open = results.length > 0 && document.activeElement === field;

				if (!results.length)
					message =
						action === 'bluesky'
							? 'No matches on Bluesky.'
							: 'No suggestions. Try a full handle or DID.';
			}
		} catch {
			if (!controller.signal.aborted)
				message =
					action === 'resolve'
						? 'Could not verify this handle. Check it or paste a DID.'
						: 'Suggestions unavailable. Try a full handle or DID.';
		} finally {
			if (!controller.signal.aborted) pending = '';
		}
	}

	async function navigate(event: KeyboardEvent) {
		if (event.isComposing || disabled) return;

		if (event.key === 'Escape') {
			event.preventDefault();

			if (open || pending) cancel();
			else edit('');
		} else if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && matches.length) {
			event.preventDefault();
			open = true;

			if (event.altKey) return;
			active =
				event.key === 'ArrowDown'
					? (active + 1) % matches.length
					: (active <= 0 ? matches.length : active) - 1;
			await tick();
			document.getElementById(`${id}-${active}`)?.scrollIntoView({ block: 'nearest' });
		} else if (event.key === 'Enter' && !did && query) {
			event.preventDefault();

			if (pending === 'resolve') return;

			if (open && active >= 0) void lookup('resolve', matches[active]);
			else if (fullHandle(identifier)) void lookup('resolve');
			else message = 'Choose a suggestion or enter a full handle or DID.';
		}
	}
</script>

<div class="m-field__root picker">
	<label class="m-field__label" for={id}>{label}</label>
	<div class="m-input__root">
		<span class="m-input__addon" data-side="start" aria-hidden="true"
			><span class="m-icon">person_search</span></span
		>
		<input
			bind:this={field}
			{id}
			class="m-input__control"
			role="combobox"
			type="text"
			autocomplete="off"
			autocapitalize="none"
			spellcheck="false"
			maxlength="512"
			placeholder="@handle or DID"
			{disabled}
			value={input}
			aria-autocomplete="list"
			aria-expanded={open}
			aria-controls={open ? `${id}-list` : undefined}
			aria-activedescendant={open && active >= 0 ? `${id}-${active}` : undefined}
			aria-describedby="{id}-help"
			oninput={(event) => edit(event.currentTarget.value)}
			onkeydown={navigate}
			onfocus={() => (open = matches.length > 0)}
			onblur={() => {
				open = false;
				active = -1;
			}}
		/>
	</div>
	{#if query && !did}
		<div class="actions">
			{#if fullHandle(identifier)}
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					disabled={disabled || pending === 'resolve'}
					onclick={() => {
						field.focus();
						void lookup('resolve');
					}}>Check account</button
				>
				{#if identifier !== query}<span class="m-field__help">@{identifier}</span>{/if}
			{/if}
			{#if prefix && query.length >= 3}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					title="Send this search to Bluesky"
					disabled={disabled || pending === 'bluesky' || pending === 'resolve'}
					onclick={() => {
						field.focus();
						void lookup('bluesky');
					}}>Search Bluesky</button
				>
			{/if}
		</div>
	{/if}
	<div class="m-field__help" role="status" id="{id}-help">
		{#if did && handle}
			@{handle} · <bdi>{did}</bdi>
		{:else if pending === 'resolve'}Checking account…
		{:else if pending}Searching…
		{:else if message}{message}
		{:else if open}{matches.length} {matches.length === 1 ? 'suggestion' : 'suggestions'}
		{:else if !did}Search Motet or check a full handle.
		{/if}
	</div>
	{#if open}
		<div id="{id}-list" class="m-listbox__root" role="listbox" aria-label={label}>
			{#each matches as player, i (`${player.did}-${i}`)}
				<button
					type="button"
					id="{id}-{i}"
					role="option"
					tabindex="-1"
					class="m-listbox__option"
					aria-selected={i === active}
					data-active={i === active || undefined}
					onmousedown={(event) => event.preventDefault()}
					onclick={() => lookup('resolve', player)}
				>
					<span class="m-listbox__optionText">
						<span class="m-listbox__optionLabel"
							>@{#if player.handle.toLowerCase().startsWith(query.toLowerCase())}<mark
									>{player.handle.slice(0, query.length)}</mark
								>{player.handle.slice(query.length)}{:else}{player.handle}{/if}</span
						>
						<span class="m-listbox__optionDescription">{player.did}</span>
					</span>
				</button>
			{/each}
		</div>
	{/if}
</div>

<style>
	.picker {
		min-width: 0;
		overflow-wrap: anywhere;
	}
	input {
		font-size: 16px;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
	}
	.m-listbox__root {
		min-width: 0;
		max-height: min(230px, 40vh);
	}
	.m-listbox__option {
		width: 100%;
		text-align: start;
	}
	.m-listbox__option:hover {
		background-color: var(--surface-quiet);
	}
	.m-listbox__optionLabel {
		white-space: normal;
	}
</style>
