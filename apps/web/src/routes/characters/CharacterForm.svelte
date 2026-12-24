<script lang="ts">
	import { goto } from '$app/navigation';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { characterContext, ownerSheet, type CharacterContext } from './context.js';
	import { validPortrait } from './portrait.js';
	import { onMount } from 'svelte';
	import {
		at_motet_pilot_createcharacter as create,
		type at_motet_pilot_auth_getsession as auth
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { nextTid } from '#lib/tid.js';
	import { isString } from '#lib/text.js';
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

	let {
		player,
		context,
		standalone = false
	}: { player: auth.GetSessionOutput; context?: CharacterContext; standalone?: boolean } = $props();

	let preparing = $state(false);
	let portraitJpeg = $state<string>();
	let renew = $state<'refused' | 'retry-only'>();
	let savedForRenewal = $state(false);
	let restored = $state<CharacterContext>();
	const destination = $derived(restored ?? context);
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

	guardProse(
		() =>
			!published &&
			!(renew && savedForRenewal) &&
			!!(preparing || portraitJpeg || name || summary || changed(sheet))
	);

	// Only keep explicitly submitted public content. Reloading never sends it.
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
					(draft.sheet === undefined || validDraftSheet(draft.sheet)) &&
					(draft.portraitJpeg === undefined || validPortrait(draft.portraitJpeg))
				) {
					/* oxlint-enable anti-slop/no-runtime-typeof */
					pending = draft.op;
					name = draft.name;
					summary = draft.summary ?? '';
					sheet = draft.sheet ?? {};
					portraitJpeg = draft.portraitJpeg;

					if (
						draft.publicationRefused === true ||
						(portraitJpeg && draft.portraitRefused === true)
					) {
						renew = 'refused';
						savedForRenewal = true;
						message = portraitJpeg
							? 'Retry publication with your portrait, or continue without it.'
							: 'Retry publication after updating your account permissions.';
					} else message = unconfirmed;

					// Renewal returns only to the pathname. Recover this attempt's scene in the same World.
					if (
						standalone &&
						context &&
						!context.scene &&
						draft.returnWorld === context.world &&
						isString(draft.returnScene)
					) {
						restored = characterContext(context.world, draft.returnScene);
					}
				}
			}
		} catch {
			// Storage can be blocked. Keep retries available while this page stays open.
		}

		return () => {
			active = false;
		};
	});

	function remember(attempt: create.CreateCharacterInput): boolean {
		try {
			sessionStorage.setItem(key, JSON.stringify(attempt));

			return true;
		} catch {
			return false;
		}
	}

	function forget(): void {
		pending = '';
		message = '';
		renew = undefined;

		try {
			sessionStorage.removeItem(key);
		} catch {
			// Storage can be blocked.
		}
	}

	async function publish(): Promise<void> {
		if (!active || sending || published || preparing) return;
		// A refusal now says nothing about an earlier attempt with a lost reply.
		const canChange = !pending || renew === 'refused';
		const title = name.trim();

		message = checkText(title, summary, sheet);

		if (message) return;

		pending ||= nextTid();

		const draft: create.CreateCharacterInput = {
			author: player.did,
			op: pending,
			name: title,
			summary: summary || undefined,
			sheet: changed(sheet) ? publicSheet(sheet) : undefined,
			portraitJpeg
		};

		const attempt =
			standalone && destination?.scene
				? { ...draft, returnWorld: destination.world, returnScene: destination.scene }
				: draft;

		const stored = remember(attempt);

		// A lost retry must never restore the earlier refusal as permission to edit.
		if (!stored && renew === 'refused' && savedForRenewal) {
			message = 'Could not update the saved card. Free up browser storage before retrying.';

			return;
		}

		sending = true;
		renew = undefined;

		try {
			const result = await procedure<create.CreateCharacterInput, create.CreateCharacterOutput>(
				create.CreateCharacterNsid,
				draft,
				AbortSignal.timeout(35_000)
			);

			if (!active) return;

			if (
				!cardMatches(result, draft.author, draft.op) ||
				result.name !== title ||
				(result.summary ?? '') !== summary ||
				result.hasPortrait !== (portraitJpeg ? true : undefined) ||
				changed(sheet, result.sheet)
			) {
				throw new Error('Unconfirmed character');
			}

			published = draft.op;
			forget();
			await goto(ownerSheet(player.did, published, destination), { invalidateAll: true });
		} catch (cause) {
			if (!active) return;

			if (published) {
				message = 'Character published. Use the link below to open the card.';
			} else if (
				cause instanceof XrpcError &&
				((canChange && cause.status === 400) || cause.error === 'CharacterConflict')
			) {
				forget();
				message =
					cause.error === 'CharacterConflict'
						? 'Another card already exists at that address. Publish again to create a separate character.'
						: 'Check the card before publishing again.';
			} else if (
				cause instanceof XrpcError &&
				cause.status === 403 &&
				cause.error === 'OAuthSessionRequired'
			) {
				renew = canChange ? 'refused' : 'retry-only';
				savedForRenewal = canChange ? remember({ ...attempt, publicationRefused: true }) : stored;
				message = 'Update permissions with your account provider, then retry publication.';
			} else if (cause instanceof XrpcError && (cause.status === 401 || cause.status === 403)) {
				message = `Check that you’re still signed in as ${accountLabel(player)} before retrying.`;
			} else {
				message = unconfirmed;
			}
		} finally {
			sending = false;
		}
	}
</script>

<section class="m-page__panel" aria-labelledby="new-character">
	<svelte:element this={standalone ? 'h1' : 'h2'} class="title" id="new-character"
		>New character</svelte:element
	>
	<p>
		You can use this public card in more than one World.
		{#if context}It joins the World directory after your first public post as this character.{/if}
	</p>
	<CardFields
		bind:name
		bind:summary
		bind:sheet
		bind:portraitJpeg
		bind:preparing
		{player}
		{locked}
	/>
	<p id="public-warning">
		Publishing as <strong><bdi>{accountLabel(player)}</bdi></strong>. Anyone can read and copy the
		card and portrait.
	</p>
	{#if message}<p role="alert">{message}</p>{/if}
	{#if renew}
		{#if !savedForRenewal}
			<p>Copy your text first. This browser can’t save the card while you update permissions.</p>
		{/if}
		<RenewSession actor={player.did} disabled={sending} />
		{#if portraitJpeg && renew === 'refused'}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				onclick={() => {
					forget();
					portraitJpeg = undefined;
				}}>Continue without portrait</button
			>
		{/if}
	{/if}
	{#if published}
		<a
			class="m-button m-button--variant_tonal"
			href={ownerSheet(player.did, published, destination)}>Full card</a
		>
	{:else}
		<button
			type="button"
			onclick={publish}
			class="m-button m-button--variant_filled"
			disabled={!active || sending || preparing}
			aria-describedby="public-warning"
			>{sending ? 'Publishing…' : pending ? 'Retry publication' : 'Publish character'}</button
		>
		{#if pending && !sending}
			<button
				type="button"
				class="m-button m-button--variant_text"
				onclick={() => {
					if (!window.confirm('Discard this attempt? The character might already be public.'))
						return;
					forget();
					portraitJpeg = undefined;
					name = '';
					restored = undefined;
					summary = '';
					sheet = {};
				}}>Start over</button
			>
		{/if}
	{/if}
</section>

<style>
	section.m-page__panel {
		overflow-wrap: anywhere;
		padding: clamp(14px, 3vw, 28px);
		gap: 16px;
	}
	.title {
		margin: 0;
		font: var(--display-weight, 600) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	p {
		margin: 0;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
