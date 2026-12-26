<script lang="ts">
	import { goto } from '$app/navigation';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { characterContext, ownerSheet, type CharacterContext } from './context.js';
	import { validPortrait } from './portrait.js';
	import { onMount, untrack } from 'svelte';
	import {
		at_motet_pilot_createcharacter as create,
		at_motet_pilot_applications as applications,
		type at_motet_pilot_worlddefs as defs,
		type at_motet_pilot_auth_getsession as auth
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { nextTid } from '#lib/tid.js';
	import { isString } from '#lib/text.js';
	import { resolve } from '$app/paths';
	import { changeListing, listingIssue, publicMember } from './listing.js';
	import { accountLabel, subscribeAccounts } from '#lib/components/accounts.js';
	import CardFields from './CardFields.svelte';
	import {
		cardMatches,
		changed,
		filled,
		checkText,
		publicSheet,
		validDraftSheet,
		type Sheet
	} from './card.js';

	let {
		player,
		context,
		worldName,
		sheetFields,
		application,
		archived = false,
		suspended = false,
		onback,
		standalone = false
	}: {
		player: auth.GetSessionOutput;
		context?: CharacterContext;
		worldName?: string;
		sheetFields?: defs.Field[];
		application?: { draft: defs.CharacterDraft; version: string };
		archived?: boolean;
		suspended?: boolean;
		onback?: () => void;
		standalone?: boolean;
	} = $props();

	// A return link on the personal shelf is not a request to join a directory.
	let personalRetry = $state(false);

	const world = $derived(
		!personalRetry && (worldName !== undefined || application) ? context?.world : undefined
	);

	const author = untrack(() => player.did);
	const initial = untrack(() => application?.draft);
	const fields = untrack(() => (initial ? initial.fields : sheetFields));

	function initialSheet(): Sheet {
		return fields ? { fields, answers: initial?.answers ?? [] } : {};
	}

	let preparing = $state(false);
	let portraitJpeg = $state<string>();
	let renew = $state<'refused' | 'retry-only'>();
	let snapshot = $state<string | null>(null);
	let editor = $state(0);
	let restored = $state<CharacterContext>();
	const destination = $derived(restored ?? context);
	let name = $state(initial?.name ?? '');
	let summary = $state(initial?.summary ?? '');
	let sheet = $state<Sheet>(initialSheet());
	let validate = $state(false);
	const issue = $derived(validate ? checkText(name.trim(), summary, sheet) : '');
	let listed = $state(false);
	let unsavedReceipt = $state(false);
	let noAccess = $state(false);
	let pending = $state('');
	let collision = $state(false);
	let published = $state('');
	let sending = $state(false);
	let message = $state('');

	// Separate a reviewed submission from an unrelated card in the same tab.
	const personalKey = $derived(`motet.publishCharacter.v1:${player.did}`);

	const key = $derived(
		personalKey + (world ? `:${world}` : '') + (application ? `:${application.version}` : '')
	);

	let requests: AbortController;

	const unconfirmed =
		'Publication was not confirmed. Check your cards or retry the same character.';

	const cleanupIssue =
		'Card published and listed. Check your application to discard any remaining private draft.';

	// Before hydration, standalone forms render with their controls locked.
	let active = $state<boolean>();
	const locked = $derived(!active || archived || sending || !!pending || !!published);

	const confirmLeave = guardProse(
		() =>
			unsavedReceipt ||
			(!published &&
				!(renew && snapshot && pending) &&
				(!!pending ||
					preparing ||
					!!portraitJpeg ||
					name !== (initial?.name ?? '') ||
					summary !== (initial?.summary ?? '') ||
					(initial ? changed(sheet, initialSheet()) : filled(sheet))))
	);

	const tid = /^[234567abcdefghij][234567a-z]{12}$/;

	// The old personal key could include a return link, not consent to a World listing.
	function restore() {
		const scoped = sessionStorage.getItem(key);
		snapshot = scoped;
		const fallback = !scoped && world && !application;
		const saved = fallback ? sessionStorage.getItem(personalKey) : scoped;

		if (!saved) return;
		const draft: create.CreateCharacterInput = JSON.parse(saved);

		if (
			!draft ||
			draft.author !== player.did ||
			(world && draft.returnWorld !== world) ||
			(draft.published === true && (!world || fallback)) ||
			!isString(draft.op) ||
			!tid.test(draft.op) ||
			!isString(draft.name) ||
			(draft.summary !== undefined && !isString(draft.summary)) ||
			(draft.sheet !== undefined && !validDraftSheet(draft.sheet)) ||
			(draft.portraitJpeg !== undefined && !validPortrait(draft.portraitJpeg))
		)
			return;

		if (fallback) {
			personalRetry = true;
			snapshot = saved;
		}

		name = draft.name;
		summary = draft.summary ?? '';
		sheet = draft.sheet ?? {};
		portraitJpeg = draft.portraitJpeg;

		// Permission renewal returns only to the pathname.
		if (isString(draft.returnWorld)) {
			restored = characterContext(
				draft.returnWorld,
				isString(draft.returnScene) ? draft.returnScene : null
			);
		}

		if (draft.published === true) {
			published = draft.op;
			listed = !!application && draft.listed === true;

			if (listed) message = cleanupIssue;

			return;
		}

		pending = draft.op;

		if (draft.membershipRefused === true) {
			renew = 'retry-only';
			message = 'Retry publication to check your membership.';
		} else if (
			draft.publicationRefused === true ||
			(portraitJpeg && draft.portraitRefused === true)
		) {
			renew = 'refused';
			message = portraitJpeg
				? 'Retry publication with your portrait, or continue without it.'
				: 'Retry publication after updating your account permissions.';
		} else message = unconfirmed;
	}

	// Only keep explicitly submitted public content. Reloading never sends it.
	onMount(() => {
		try {
			restore();
		} catch {
			// Storage can be blocked or the saved JSON damaged.
		}
	});

	$effect(() => {
		if (suspended) return;

		function start() {
			requests = new AbortController();
			active = true;
			window.addEventListener('motet:stale-account', stop, { signal: requests.signal });
			window.addEventListener('motet:leaving-account', stop, { signal: requests.signal });
		}

		function stop() {
			active = false;
			requests.abort();

			if (sending && pending) message = unconfirmed;
			else if (sending && listed) message = cleanupIssue;
			sending = false;
		}

		start();

		// Application drafts must wait for the parent to verify the draft version too.
		if (initial) return stop;

		const unsubscribe = subscribeAccounts(([current]) => {
			if (document.hidden || current?.did !== author || player.did !== author) stop();
			else if (!active) start();
		});

		return () => {
			unsubscribe();
			stop();
		};
	});

	// A restored document must not replace or clear a newer attempt in this tab.
	function remember(attempt: create.CreateCharacterInput) {
		try {
			if (sessionStorage.getItem(key) !== snapshot) return 'changed';
			const value = JSON.stringify(attempt);
			sessionStorage.setItem(key, value);
			snapshot = value;

			return 'saved';
		} catch {
			return 'unavailable';
		}
	}

	function forget() {
		if (snapshot) {
			try {
				if (sessionStorage.getItem(key) === snapshot) sessionStorage.removeItem(key);
			} catch {
				message = 'Could not clear the saved attempt. Check your browser storage.';

				return false;
			}
		}

		snapshot = null;
		pending = '';
		message = '';
		renew = undefined;
		noAccess = false;

		return true;
	}

	function startOver() {
		if (!active || sending || preparing) return;

		const warning = published
			? 'Stop retrying the listing? This won’t change the card, the directory or any private draft.'
			: 'Discard this attempt? The character might already be public.';

		if (!window.confirm(warning) || !forget()) return;
		published = '';
		unsavedReceipt = false;
		collision = false;
		personalRetry = false;
		portraitJpeg = undefined;
		restored = undefined;
		name = initial?.name ?? '';
		summary = initial?.summary ?? '';
		sheet = initialSheet();
		validate = false;
		editor++;
		onback?.();
	}

	function signal(session: AbortSignal) {
		return AbortSignal.any([session, AbortSignal.timeout(35_000)]);
	}

	function accepted(result: applications.ApplicationsOutput, did: string, version: string) {
		const entry = result.applications[0];

		return (
			result.world === did &&
			result.member === true &&
			!result.details?.config?.archived &&
			result.applications.length === 1 &&
			entry.member === author &&
			entry.status === 'accepted' &&
			entry.version === version
		);
	}

	async function checkWorld(did: string, session: AbortSignal) {
		const actor = player.did;
		const membership = await publicMember(actor, did, signal(session));

		if (session.aborted || archived) return;

		if (membership === 'member' || membership === 'owner') {
			if (!application) return { publicationKey: undefined };

			// Another tab can finish or discard this draft without changing membership.
			const result = await procedure<
				applications.ApplicationsInput,
				applications.ApplicationsOutput
			>(
				applications.ApplicationsNsid,
				{ actor, world: did, action: 'status' },
				signal(session),
				actor
			);

			if (session.aborted || archived) return;

			if (!result.draft || !accepted(result, did, application.version)) {
				message = 'This draft is no longer current. Copy your edits and check your application.';

				return;
			}

			const { publicationKey } = result.draft;
			const previous = application.draft.publicationKey;

			if (
				(previous !== undefined && previous !== publicationKey) ||
				(publicationKey !== undefined &&
					(!isString(publicationKey) ||
						!tid.test(publicationKey) ||
						(pending && pending !== publicationKey)))
			) {
				message = 'The card for this draft changed. Copy your edits and check your application.';

				return;
			}

			return { publicationKey };
		}

		renew = undefined;
		noAccess = true;
		message =
			membership === 'private'
				? 'This World uses members-only characters. No card was sent this time.'
				: membership === 'archived'
					? 'This World is archived.'
					: 'Join this World before adding a character.';
	}

	// A second tab has no access to the first tab's saved request. Both must
	// agree on one public record key before either can write to the repo.
	async function reserveCharacter(did: string, version: string, op: string, session: AbortSignal) {
		try {
			const result = await procedure<
				applications.ApplicationsInput,
				applications.ApplicationsOutput
			>(
				applications.ApplicationsNsid,
				{ actor: author, world: did, action: 'reserveCharacter', version, op },
				signal(session),
				author
			);

			if (session.aborted || archived) return false;

			if (result.draft === undefined && accepted(result, did, version)) return true;
		} catch (cause) {
			if (session.aborted) return false;

			if (cause instanceof XrpcError && cause.error === 'OAuthSessionRequired')
				renew = 'retry-only';

			if (cause instanceof XrpcError && cause.status === 409) {
				message = 'Another attempt may have started. Copy your edits and check your application.';

				return false;
			}
		}

		message = 'Could not confirm the reservation. No card was sent this time.';

		return false;
	}

	// Save each confirmed step before attempting the next. Keep only the public
	// card reference and title once publication is confirmed.
	function saveReceipt() {
		const saved = remember({
			author: player.did,
			op: published,
			name: name.trim(),
			returnWorld: world,
			published: true,
			listed
		});

		unsavedReceipt = saved !== 'saved';

		if (unsavedReceipt) {
			message =
				saved === 'changed'
					? 'Another attempt is saved in this tab. Check your cards before leaving.'
					: 'Couldn’t save the receipt. Free up browser storage and retry before leaving.';
		}

		return !unsavedReceipt;
	}

	async function finish(session: AbortSignal) {
		if (!active || archived || !published || !world || (listed && !unsavedReceipt)) return;
		const actor = player.did;
		sending = true;
		message = '';
		renew = undefined;

		try {
			if (!listed) {
				if (application && !saveReceipt()) return;
				await changeListing(
					{ actor, world, action: 'add', author: actor, rkey: published, op: published },
					signal(session)
				);

				if (session.aborted) return;
				listed = true;
			}

			if (application) {
				if (!saveReceipt()) return;
				await procedure<applications.ApplicationsInput, applications.ApplicationsOutput>(
					applications.ApplicationsNsid,
					{
						actor,
						world,
						action: 'discardDraft',
						version: application.version,
						op: `published-${published}`
					},
					signal(session),
					actor
				);
			}

			if (!session.aborted) forget();
		} catch (cause) {
			if (session.aborted) return;

			if (listed) {
				message = cleanupIssue;
			} else {
				if (cause instanceof XrpcError && cause.error === 'OAuthSessionRequired')
					renew = 'retry-only';
				message = listingIssue(cause);
			}

			return;
		} finally {
			if (!session.aborted) sending = false;
		}

		if (!session.aborted) await openCard(session);
	}

	async function openCard(session: AbortSignal) {
		try {
			await goto(ownerSheet(player.did, published, destination), { invalidateAll: true });
		} catch {
			if (!session.aborted) message = 'Character published. Use the link below to open the card.';
		}
	}

	async function publish(): Promise<void> {
		if (!active || archived || sending || published || preparing || collision) return;
		// A refusal now says nothing about an earlier attempt with a lost reply.
		const session = requests.signal;
		const canChange = !pending || renew === 'refused';
		const title = name.trim();

		message = '';
		noAccess = false;
		validate = true;

		if (issue) return;
		validate = false;

		if (application && !world) {
			message = 'Could not verify the World for this draft. Check your application.';

			return;
		}

		const draft: create.CreateCharacterInput = {
			author: player.did,
			op: pending || application?.draft.publicationKey || nextTid(),
			name: title,
			summary: summary || undefined,
			sheet: changed(sheet) ? publicSheet(sheet) : undefined,
			portraitJpeg
		};

		const savedAttempt = () => ({
			...draft,
			returnWorld: world ?? restored?.world,
			returnScene: world ? destination?.scene : restored?.scene,
			// Reserve space for the receipt before sending, even near the storage quota.
			published: world ? false : undefined,
			listed: application ? false : undefined
		});

		let reserve = false;

		if (world) {
			sending = true;

			try {
				const checked = await checkWorld(world, session);

				if (!checked || session.aborted || archived) return;

				if (checked.publicationKey) draft.op = checked.publicationKey;
				else reserve = !!application;

				if (draft.op === application?.version) {
					message = 'Could not verify the card for this draft. Check your application.';

					return;
				}
			} catch (cause) {
				if (session.aborted) return;

				if (cause instanceof XrpcError && cause.error === 'OAuthSessionRequired') {
					renew = 'retry-only';

					if (!pending && remember({ ...savedAttempt(), membershipRefused: true }) === 'saved')
						pending = draft.op;
				}

				message = application
					? 'Could not verify your application. No card was sent this time.'
					: 'Could not verify World membership. No card was sent this time.';

				return;
			} finally {
				if (!session.aborted) sending = false;
			}
		}

		const attempt = savedAttempt();
		const stored = remember(attempt);

		if (stored === 'changed') {
			message = 'Another attempt is saved in this tab. Copy your changes and reload to check it.';

			return;
		}

		// The reservation preserves the address, not the player's reviewed edits.
		if (stored === 'unavailable' && (snapshot || application)) {
			message = 'No card sent this time. Free up browser storage before retrying.';

			return;
		}

		pending = draft.op;
		sending = true;
		renew = undefined;

		try {
			if (reserve && application && world) {
				const confirmed = await reserveCharacter(world, application.version, draft.op, session);

				if (!confirmed || session.aborted || archived) return;
			}

			const result = await procedure<create.CreateCharacterInput, create.CreateCharacterOutput>(
				create.CreateCharacterNsid,
				draft,
				signal(session),
				player.did
			);

			if (session.aborted) return;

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
			pending = '';

			if (world) {
				if (!application) remember({ ...attempt, published: true });
				await finish(session);
			} else {
				forget();
				await openCard(session);
			}
		} catch (cause) {
			if (session.aborted) return;

			if (application && cause instanceof XrpcError && cause.error === 'CharacterConflict') {
				collision = true;
				message =
					'A different card already exists at this address. Review it before listing it yourself.';
			} else if (
				cause instanceof XrpcError &&
				((canChange && cause.status === 400) || cause.error === 'CharacterConflict')
			) {
				if (!forget()) return;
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

				if (canChange) remember({ ...attempt, publicationRefused: true });
				message = 'Update permissions with your account provider, then retry publication.';
			} else if (cause instanceof XrpcError && (cause.status === 401 || cause.status === 403)) {
				message = `Check that you’re still signed in as ${accountLabel(player)} before retrying.`;
			} else {
				message = unconfirmed;
			}
		} finally {
			if (!session.aborted) sending = false;
		}
	}
</script>

{#if !suspended && player.did === author && (active ?? !application)}
	<section class="m-page__panel" aria-labelledby="new-character">
		<svelte:element this={standalone ? 'h1' : 'h2'} class="title" id="new-character"
			>{published ? name : 'New character'}</svelte:element
		>
		{#if published}
			<p>
				Published by <bdi>{accountLabel(player)}</bdi
				>.{#if world && !listed && !sending && !message}
					Listing in <bdi>{worldName}</bdi> not confirmed.{/if}
			</p>
		{:else}
			{#if application}
				{#if application.draft.publicationKey && !pending}
					<p>Publication already started for this draft. Check your cards before trying again.</p>
				{/if}
				<p>Review your answers. After listing the card, Motet removes the private draft.</p>
			{:else if !world && restored}
				<p>This personal card won’t be added to a World directory.</p>
			{/if}
			{#key editor}
				<CardFields
					publicReferences
					{world}
					bind:name
					bind:summary
					bind:sheet
					bind:portraitJpeg
					bind:preparing
					{player}
					{locked}
				/>
			{/key}
			<p id="public-warning">
				Publishing as <strong><bdi>{accountLabel(player)}</bdi></strong>. Anyone can read and copy
				the card and portrait.{#if world}
					Motet will also ask to list the card in <bdi>{worldName}</bdi>.{/if}
			</p>
		{/if}
		{#if archived}<p>This World is archived.</p>{/if}
		{#if message || issue}<p role="alert">{message || issue}</p>{/if}
		{#if noAccess && world}
			<a href={resolve('/w/[world]/members', { world: encodeURIComponent(world) })}
				>Check membership</a
			>
		{/if}
		{#if renew && application && world && !pending && !published}
			<p>Browser storage is unavailable. Keep this tab open while you update permissions.</p>
			<a
				href={resolve('/w/[world]/apply', { world: encodeURIComponent(world) })}
				target="_blank"
				rel="noopener">Check application in a new tab</a
			>
		{:else if renew}
			{#if !snapshot || (!published && !pending)}
				<p>Copy your text first. This browser can’t save the card while you update permissions.</p>
			{/if}
			<RenewSession actor={player.did} disabled={!active || sending || archived} />
			{#if portraitJpeg && renew === 'refused'}
				<button
					type="button"
					class="m-button m-button--variant_outline"
					disabled={!active || sending || archived}
					onclick={() => {
						if (forget()) portraitJpeg = undefined;
					}}>Continue without portrait</button
				>
			{/if}
		{/if}
		{#if published}
			{#if world && (!listed || unsavedReceipt)}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={!active || archived || sending}
					onclick={() => finish(requests.signal)}
					>{listed
						? 'Save receipt and discard draft'
						: sending
							? 'Adding to World…'
							: 'Retry World listing'}</button
				>
			{/if}
			<a
				class="m-button m-button--variant_tonal"
				href={ownerSheet(player.did, published, destination)}>Full card</a
			>
		{:else if collision}
			<a
				class="m-button m-button--variant_tonal"
				data-sveltekit-preload-data="false"
				href={ownerSheet(player.did, pending, destination)}>Review existing card</a
			>
		{:else}
			<button
				type="button"
				onclick={publish}
				class="m-button m-button--variant_filled"
				disabled={!active || archived || sending || preparing}
				aria-describedby="public-warning"
				>{sending ? 'Publishing…' : pending ? 'Retry publication' : 'Publish character'}</button
			>
		{/if}
		{#if !sending && (pending || (published && world && !listed))}
			<button
				type="button"
				class="m-button m-button--variant_text"
				disabled={!active}
				onclick={startOver}>{published ? 'Stop retrying' : 'Start over'}</button
			>
		{/if}
		{#if onback}
			<button
				type="button"
				class="m-button m-button--variant_text"
				disabled={!active || sending || preparing}
				onclick={() => {
					if (
						published &&
						!listed &&
						!unsavedReceipt &&
						!window.confirm('Leave without confirming the listing?')
					)
						return;
					if (confirmLeave()) onback?.();
				}}>Back to application</button
			>
		{/if}
	</section>
{/if}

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
