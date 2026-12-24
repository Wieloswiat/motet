<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		at_motet_pilot_listcharacters as list,
		at_motet_pilot_character as character
	} from '@motet/lexicons';
	import { query } from '#lib/api.js';

	let {
		actor,
		includePitch,
		choose
	}: { actor: string; includePitch: boolean; choose: (name: string, summary?: string) => void } =
		$props();

	let page = $state.raw<list.ListCharactersOutput>();
	let busy = $state(false);
	let issue = $state('');
	const controller = new AbortController();

	onDestroy(() => controller.abort());

	async function load(cursor?: string) {
		if (busy) return;
		busy = true;
		issue = '';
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
			page = cards;
		} catch {
			issue = 'Could not load your characters. You can still enter a name.';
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
					choose(card.name, includePitch ? card.summary : undefined);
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
		onclick={() => load()}
		><span class="m-icon" aria-hidden="true">person</span>Copy {includePitch
			? 'name and summary'
			: 'name'} from a public character</button
	>
{/if}
{#if issue}<p role="alert">{issue}</p>{/if}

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
