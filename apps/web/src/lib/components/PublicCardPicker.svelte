<script lang="ts">
	import { onDestroy } from 'svelte';
	import { resolve } from '$app/paths';
	import { page as current } from '$app/state';
	import {
		at_motet_pilot_listcharacters as list,
		at_motet_pilot_character as character
	} from '@motet/lexicons';
	import { query, XrpcError } from '#lib/api.js';
	import RenewSession from './RenewSession.svelte';

	let {
		actor,
		label,
		choose,
		renewHere = false
	}: {
		actor: string;
		label: string;
		choose: (card: list.Card) => void;
		renewHere?: boolean;
	} = $props();

	let page = $state.raw<list.ListCharactersOutput>();
	let busy = $state(false);
	let issue = $state<'renew' | 'failed'>();
	const controller = new AbortController();

	onDestroy(() => controller.abort());

	async function load(cursor?: string) {
		if (busy) return;
		busy = true;
		issue = undefined;
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(12000)]);

		try {
			const cards = await query<list.ListCharactersOutput>(
				(url, init) =>
					fetch(url, {
						...init,
						headers: { accept: 'application/json', 'X-Motet-Account': actor },
						signal,
						mode: 'same-origin',
						redirect: 'error',
						cache: 'no-store'
					}),
				list.ListCharactersNsid,
				{ cursor }
			);

			// A tab can switch the shared account before this lookup returns.
			if (
				cards.characters.some(
					(card) => card.uri !== `at://${actor}/${character.CharacterNsid}/${card.rkey}`
				)
			)
				throw new Error('Character owner mismatch');

			if (!signal.aborted) page = cards;
		} catch (cause) {
			if (controller.signal.aborted) return;

			if (cause instanceof XrpcError && [401, 403].includes(cause.status)) page = undefined;
			issue =
				cause instanceof XrpcError && cause.error === 'OAuthSessionRequired' ? 'renew' : 'failed';
		} finally {
			busy = false;
		}
	}
</script>

{#if page}
	<div>
		{#each page.characters as card (card.uri)}
			<button
				class="m-button m-button--variant_outline m-button--size_sm"
				type="button"
				disabled={busy}
				onclick={() => {
					choose(card);
					page = undefined;
				}}>{card.name}</button
			>
		{:else}
			<p class="m-field__help">No public characters on this page.</p>
		{/each}
		{#if page.cursor}<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				disabled={busy}
				onclick={() => load(page?.cursor)}>Next characters</button
			>{/if}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			disabled={busy}
			onclick={() => (page = undefined)}>Cancel</button
		>
	</div>
{:else}
	<button
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		disabled={busy}
		onclick={() => load()}><span class="m-icon" aria-hidden="true">person</span>{label}</button
	>
{/if}
{#if issue === 'renew'}
	{#if renewHere}
		<p role="alert">Update permissions to load your public characters.</p>
		<RenewSession {actor} />
	{:else}
		{@const world = current.data.world?.did}
		<p role="alert">
			Keep your answers here. In another tab, open
			{#if world}
				<a
					href={resolve('/w/[world]/characters', { world: encodeURIComponent(world) })}
					target="_blank"
					rel="noopener noreferrer">World characters</a
				>
			{:else}World characters{/if}
			and choose Add existing character, then Update permissions.
		</p>
	{/if}
{:else if issue}
	<p role="alert">Could not load your characters. Try again.</p>
{/if}

<style>
	div {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}
	button {
		white-space: normal;
		overflow-wrap: anywhere;
		justify-self: start;
		max-width: 100%;
	}
</style>
