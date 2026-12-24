<script lang="ts">
	import { goto, invalidateAll } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onMount, tick } from 'svelte';
	import {
		at_motet_pilot_updatecharacter as edit,
		at_motet_pilot_deletecharacter as remove,
		type at_motet_pilot_listcharacters as list
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import { cardMatches, changed, checkText, publicSheet, type Sheet } from '../card.js';
	import CardFields from '../CardFields.svelte';

	let { card, player }: { card: list.Card; player: Account } = $props();
	let mode = $state<'edit' | 'delete' | null>(null);
	let name = $state('');
	let summary = $state('');
	let sheet = $state<Sheet>({});
	let busy = $state(false);
	let message = $state('');
	let confirmed = $state(false);
	let stale = $state(false);
	let panel = $state<HTMLElement>();
	let active = $state(false);

	const unsaved = $derived(
		name !== card.name || summary !== (card.summary ?? '') || changed(sheet, card.sheet)
	);

	guardProse(() => mode === 'edit' && !confirmed && unsaved);

	onMount(() => {
		active = true;

		return () => {
			active = false;
		};
	});

	async function start(action: 'edit' | 'delete') {
		name = card.name;
		summary = card.summary ?? '';
		sheet = publicSheet(card.sheet ?? {});
		message = '';
		mode = action;
		await tick();
		panel?.focus();
	}

	async function change() {
		if (!mode || busy || confirmed || stale) return;
		const title = name.trim();
		message = mode === 'edit' ? checkText(title, summary, sheet) : '';

		if (message) return;

		if (
			mode === 'edit' &&
			title === card.name &&
			summary === (card.summary ?? '') &&
			!changed(sheet, card.sheet)
		) {
			mode = null;

			return;
		}

		busy = true;
		const version = { author: player.did, rkey: card.rkey, cid: card.cid };

		try {
			if (mode === 'edit') {
				const result = await procedure<edit.UpdateCharacterInput, edit.UpdateCharacterOutput>(
					edit.UpdateCharacterNsid,
					{
						...version,
						name: title,
						summary: summary || undefined,
						sheet: changed(sheet, card.sheet) ? publicSheet(sheet) : undefined
					},
					AbortSignal.timeout(35_000)
				);

				if (
					!cardMatches(result, version.author, version.rkey) ||
					result.name !== title ||
					(result.summary ?? '') !== summary ||
					changed(sheet, result.sheet)
				) {
					throw new Error('Unconfirmed edit');
				}

				confirmed = true;

				if (active) await invalidateAll();
			} else {
				const result = await procedure<remove.DeleteCharacterInput, remove.DeleteCharacterOutput>(
					remove.DeleteCharacterNsid,
					version,
					AbortSignal.timeout(35_000)
				);

				if (result.deleted !== true) throw new Error('Unconfirmed deletion');
				confirmed = true;

				if (active) await goto(resolve('/characters'), { invalidateAll: true, replaceState: true });
			}
		} catch (cause) {
			if (confirmed) return;

			if (
				cause instanceof XrpcError &&
				(cause.error === 'CharacterConflict' || cause.status === 404)
			) {
				stale = true;
				message =
					mode === 'edit'
						? 'This card changed or was deleted. Copy any unsaved text before reloading.'
						: 'This card changed or was deleted. Check it before trying again.';
			} else if (cause instanceof XrpcError && cause.status === 401) {
				message = 'Check that you’re still signed in as the same player.';
			} else {
				message = 'Could not confirm the change. Check your cards before trying again.';
			}
		} finally {
			busy = false;
		}
	}
</script>

{#if confirmed}
	<p role="status">
		{mode === 'delete' ? 'Card deleted.' : 'Changes published.'}
		<a href={resolve('/characters')} data-sveltekit-reload>View characters</a>
	</p>
{:else if !mode}
	<div class="actions">
		<button
			class="m-button m-button--variant_tonal"
			type="button"
			disabled={!active}
			onclick={() => start('edit')}
			><span class="m-icon" aria-hidden="true">edit</span>Edit card</button
		>
		<a
			class="m-button m-button--variant_text"
			href={resolve('/characters/public/[author]/[rkey]', {
				author: encodeURIComponent(player.did),
				rkey: card.rkey
			})}>Public view</a
		>
		<button
			class="m-button m-button--variant_text m-button--tone_danger"
			type="button"
			disabled={!active}
			onclick={() => start('delete')}>Delete card</button
		>
	</div>
{:else}
	<section class="m-page__panel" bind:this={panel} tabindex="-1" aria-labelledby="card-change">
		<h2 id="card-change">{mode === 'edit' ? 'Edit card' : 'Delete this public card?'}</h2>
		{#if mode === 'edit'}
			<CardFields bind:name bind:summary bind:sheet locked={busy} />
			<p id="effect">
				<strong>Changes are public.</strong> Anyone can copy them. The new name will also appear on
				earlier posts by {accountLabel(player)} as this character.
			</p>
		{:else}
			<p id="effect">
				Remove <strong><bdi>{card.name}</bdi></strong> from {accountLabel(player)}? This cannot be
				undone. Posts and public copies may remain.
			</p>
		{/if}
		{#if message}<p role="alert">{message}</p>{/if}
		<div class="actions">
			{#if stale}
				<a
					class="m-button m-button--variant_tonal"
					href={resolve('/characters/[rkey]', { rkey: card.rkey })}
					data-sveltekit-reload>Reload card</a
				>
			{:else}
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy}
					onclick={() => (mode = null)}>Cancel</button
				>
				<button
					class="m-button m-button--variant_filled"
					class:m-button--tone_danger={mode === 'delete'}
					type="button"
					aria-describedby="effect"
					disabled={busy}
					onclick={change}
				>
					{#if mode === 'delete'}{busy ? 'Deleting…' : 'Confirm deletion'}{:else}{busy
							? 'Publishing…'
							: 'Publish changes'}{/if}
				</button>
			{/if}
		</div>
	</section>
{/if}

<style>
	section.m-page__panel {
		gap: 16px;
		padding: 20px;
	}
	h2 {
		margin: 0;
		font: 600 18px/24px var(--font-ui);
	}
	p {
		margin: 0;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 12px;
	}
</style>
