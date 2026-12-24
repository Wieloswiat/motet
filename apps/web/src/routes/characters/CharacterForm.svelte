<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import {
		at_motet_pilot_createcharacter as create,
		type at_motet_pilot_auth_getsession as auth
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { nextTid } from '#lib/tid.js';
	import { accountLabel } from '#lib/components/accounts.js';
	import CardFields from './CardFields.svelte';
	import {
		cardMatches,
		changed,
		checkText,
		publicSheet,
		validDraftSheet,
		type Sheet
	} from './card.js';

	let { player }: { player: auth.GetSessionOutput } = $props();
	let name = $state('');
	let summary = $state('');
	let sheet = $state<Sheet>({});
	let pending = $state('');
	let published = $state('');
	let sending = $state(false);
	let message = $state('');
	let key = $derived(`motet.publishCharacter.v1:${player.did}`);

	const unconfirmed =
		'Publication was not confirmed. Check your cards or retry the same character.';

	let active = $state(false);
	let locked = $derived(!active || sending || !!pending || !!published);

	guardProse(() => !published && !!(name || summary || changed(sheet)));

	// Only keep explicitly submitted public text. Reloading never sends it.
	onMount(() => {
		active = true;

		try {
			const saved = sessionStorage.getItem(key);

			if (saved) {
				const draft: create.CreateCharacterInput = JSON.parse(saved);

				// Another tab or script may have written invalid JSON fields.
				/* oxlint-disable anti-slop/no-runtime-typeof */
				if (
					draft.author === player.did &&
					typeof draft.op === 'string' &&
					/^[234567abcdefghij][234567a-z]{12}$/.test(draft.op) &&
					typeof draft.name === 'string' &&
					(draft.summary === undefined || typeof draft.summary === 'string') &&
					(draft.sheet === undefined || validDraftSheet(draft.sheet))
				) {
					/* oxlint-enable anti-slop/no-runtime-typeof */
					pending = draft.op;
					name = draft.name;
					summary = draft.summary ?? '';
					sheet = draft.sheet ?? {};
					message = unconfirmed;
				}
			}
		} catch {
			// Storage can be blocked. Keep retries available while this page stays open.
		}

		return () => {
			active = false;
		};
	});

	function forget(): void {
		pending = '';
		message = '';

		try {
			sessionStorage.removeItem(key);
		} catch {
			// Storage can be blocked.
		}
	}

	async function publish(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (sending || published) return;
		const title = name.trim();

		message = checkText(title, summary, sheet);

		if (message) return;

		sending = true;
		pending ||= nextTid();

		const draft: create.CreateCharacterInput = {
			author: player.did,
			op: pending,
			name: title,
			summary: summary || undefined,
			sheet: changed(sheet) ? publicSheet(sheet) : undefined
		};

		try {
			sessionStorage.setItem(key, JSON.stringify(draft));
		} catch {
			// The in-memory key still protects a retry if the request times out.
		}

		try {
			const result = await procedure<create.CreateCharacterInput, create.CreateCharacterOutput>(
				create.CreateCharacterNsid,
				draft
			);

			if (!active) return;

			if (!cardMatches(result, draft.author, draft.op) || changed(sheet, result.sheet)) {
				throw new Error('Unconfirmed character');
			}

			published = draft.op;
			forget();
			await goto(resolve('/characters/[rkey]', { rkey: published }));
		} catch (cause) {
			if (!active) return;

			if (published) {
				message = 'Character published. Use the link below to open the card.';
			} else if (
				cause instanceof XrpcError &&
				(cause.status === 400 || cause.error === 'CharacterConflict')
			) {
				forget();
				message =
					cause.error === 'CharacterConflict'
						? 'Another card already exists at that address. Publish again to create a separate character.'
						: 'Check the card before publishing again.';
			} else {
				message = unconfirmed;
			}
		} finally {
			sending = false;
		}
	}
</script>

<form class="m-page__panel" onsubmit={publish} method="post">
	<h2>New character</h2>
	<CardFields bind:name bind:summary bind:sheet {locked} />
	<p id="public-warning">
		<strong>This card is public.</strong> Anyone can read and copy it, even outside Motet. It will
		be linked to {accountLabel(player)}.
	</p>
	{#if message}<p role="alert">{message}</p>{/if}
	{#if published}
		<a
			class="m-button m-button--variant_tonal"
			href={resolve('/characters/[rkey]', { rkey: published })}>Full card</a
		>
	{:else}
		<button
			type="submit"
			class="m-button m-button--variant_filled"
			disabled={!active || sending}
			aria-describedby="public-warning"
			>{sending ? 'Publishing…' : pending ? 'Retry publication' : 'Publish character'}</button
		>
		{#if pending && !sending}
			<button
				type="button"
				class="m-button m-button--variant_text"
				onclick={() => {
					forget();
					name = '';
					summary = '';
					sheet = {};
				}}>Start over</button
			>
		{/if}
	{/if}
</form>

<style>
	form.m-page__panel {
		padding: 20px;
		gap: 16px;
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
</style>
