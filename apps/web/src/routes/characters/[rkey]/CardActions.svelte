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
	import RenewSession from '#lib/components/RenewSession.svelte';
	import SheetBody from '../SheetBody.svelte';
	import { portraitUrl } from '../portrait.js';
	import { ownerSheet, type CharacterContext } from '../context.js';
	import CardFields from '../CardFields.svelte';

	let { card, player, context }: { card: list.Card; player: Account; context?: CharacterContext } =
		$props();

	let mode = $state<'edit' | 'delete' | null>(null);
	let name = $state('');
	let summary = $state('');
	let sheet = $state<Sheet>({});
	let busy = $state(false);
	let preparing = $state(false);
	let renew = $state(false);
	let portraitJpeg = $state<string>();
	let removePortrait = $state(false);
	let message = $state('');
	let validate = $state(false);
	const issue = $derived(validate ? checkText(name.trim(), summary, sheet) : '');
	let confirmed = $state(false);
	let stale = $state(false);
	let panel = $state<HTMLElement>();
	let active = $state(false);

	const unsaved = $derived(
		preparing ||
			!!portraitJpeg ||
			removePortrait ||
			name.trim() !== card.name ||
			summary !== (card.summary ?? '') ||
			changed(sheet, card.sheet)
	);

	const canDiscard = guardProse(() => mode === 'edit' && !confirmed && unsaved);

	function cancel() {
		if (!busy && !preparing && canDiscard()) mode = null;
	}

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
		validate = false;
		renew = false;
		portraitJpeg = undefined;
		removePortrait = false;
		mode = action;
		await tick();
		panel?.focus();
	}

	async function change() {
		if (!mode || busy || confirmed || stale || preparing) return;
		const title = name.trim();
		message = '';
		validate = mode === 'edit';

		if (issue) return;
		validate = false;

		if (mode === 'edit' && !unsaved) {
			mode = null;

			return;
		}

		busy = true;
		renew = false;
		const version = { author: player.did, rkey: card.rkey, cid: card.cid };

		try {
			if (mode === 'edit') {
				const result = await procedure<edit.UpdateCharacterInput, edit.UpdateCharacterOutput>(
					edit.UpdateCharacterNsid,
					{
						...version,
						name: title,
						summary: summary || undefined,
						portraitJpeg,
						removePortrait: removePortrait || undefined,
						sheet: changed(sheet, card.sheet) ? publicSheet(sheet) : undefined
					},
					AbortSignal.timeout(35_000)
				);

				if (
					!cardMatches(result, version.author, version.rkey) ||
					result.name !== title ||
					result.hasPortrait !==
						(portraitJpeg ? true : removePortrait ? undefined : card.hasPortrait) ||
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
			} else if (
				cause instanceof XrpcError &&
				cause.status === 403 &&
				cause.error === 'OAuthSessionRequired'
			) {
				renew = true;
				message =
					mode === 'edit'
						? 'Copy your edits before updating your account permissions. This page will reload.'
						: 'Update your account permissions to delete this card.';
			} else if (cause instanceof XrpcError && (cause.status === 401 || cause.status === 403)) {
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
	<SheetBody {card} author={player.did} player={accountLabel(player)}>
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
	</SheetBody>
{:else}
	<section class="m-page__panel" bind:this={panel} tabindex="-1" aria-labelledby="card-change">
		<h2 id="card-change">{mode === 'edit' ? 'Edit card' : 'Delete this public card?'}</h2>
		{#if mode === 'edit'}
			<CardFields
				publicReferences
				world={context?.world}
				bind:name
				bind:summary
				bind:sheet
				bind:preparing
				bind:portraitJpeg
				bind:removePortrait
				original={portraitUrl(player.did, card)}
				unsupportedPortrait={card.hasPortrait === false}
				{player}
				locked={busy}
			/>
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
		{#if issue || message}<p role="alert">{issue || message}</p>{/if}
		{#if renew}<RenewSession actor={player.did} disabled={busy} />{/if}
		<div class="actions">
			{#if stale}
				<a
					class="m-button m-button--variant_tonal"
					href={ownerSheet(player.did, card.rkey, context)}
					data-sveltekit-reload>Reload card</a
				>
			{:else}
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy || preparing}
					onclick={cancel}
				>
					{mode === 'delete' ? 'Keep card' : unsaved ? 'Discard changes' : 'Close editor'}
				</button>
				<button
					class="m-button m-button--variant_filled"
					class:m-button--tone_danger={mode === 'delete'}
					type="button"
					aria-describedby="effect"
					disabled={busy || preparing}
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
		padding: clamp(14px, 3vw, 28px);
		max-width: 780px;
		margin-inline: auto;
		overflow-wrap: anywhere;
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
