<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_getprofile as get,
		at_motet_pilot_updateprofile as update
	} from '@motet/lexicons';
	import { query, procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { byteLength, nameTooLong } from '#lib/text.js';
	import LanguagePicker from '#lib/components/motet/LanguagePicker.svelte';

	let { author }: { author: string } = $props();
	let original = $state<get.View>();
	let name = $state('');
	let pronouns = $state('');
	let description = $state('');
	let languages = $state<readonly string[]>([]);
	let busy = $state(false);
	let stale = $state(false);
	let message = $state('');
	let saved = $state(false);
	let controller = new AbortController();

	const segments = new Intl.Segmenter(undefined, { granularity: 'grapheme' });
	const bytes = $derived(byteLength(description));
	const count = $derived(bytes > 3000 ? null : [...segments.segment(description)].length);
	const tooLong = $derived(count === null || count > 300);
	const languageChange = $derived(languages.join() !== [...new Set(original?.languages)].join());

	const dirty = $derived(
		!!original &&
			(name !== (original.displayName ?? '') ||
				pronouns !== (original.pronouns ?? '') ||
				description !== (original.description ?? '') ||
				languageChange)
	);

	const invalid = $derived(
		nameTooLong(name) || nameTooLong(pronouns) || tooLong || languages.length > 8
	);

	const confirmLeave = guardProse(() => dirty);

	function show(profile: get.View) {
		if (profile.author !== author) throw new Error('Different player');
		original = profile;
		name = profile.displayName ?? '';
		pronouns = profile.pronouns ?? '';
		description = profile.description ?? '';
		languages = [...new Set(profile.languages)];
		stale = false;
	}

	onMount(() => {
		void load();

		return () => controller.abort();
	});

	// The editor stays mounted behind Your data. An older response must not restore a deleted profile.
	export function removed(confirmed: boolean) {
		if (controller.signal.aborted) return;
		const savedCid = !confirmed && saved ? original?.cid : undefined;
		controller.abort();
		controller = new AbortController();
		busy = false;
		saved = false;

		if (dirty) {
			stale = true;
			message = confirmed
				? 'Profile deleted. Copy any unsaved text before reloading.'
				: 'Could not confirm deletion. Copy any unsaved text before reloading.';
		} else {
			original = undefined;
			void load(savedCid);
		}
	}

	async function load(savedCid?: string) {
		if (busy || !confirmLeave()) return;
		const { signal } = controller;
		busy = true;
		message = '';
		saved = false;

		try {
			const profile = await query<get.View>(
				(url, init) =>
					fetch(url, {
						...init,
						headers: { accept: 'application/json', 'X-Motet-Account': author },
						cache: 'no-store',
						redirect: 'error',
						signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)])
					}),
				get.GetProfileNsid
			);

			if (signal.aborted) return;
			show(profile);
			saved = !!savedCid && profile.cid === savedCid;
		} catch {
			if (signal.aborted) return;
			message = 'Could not load your profile. Check your account and try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	async function save() {
		if (!original || busy || stale || !dirty || invalid) return;
		const { signal } = controller;
		busy = true;
		message = '';
		saved = false;

		const edit: update.UpdateProfileInput = {
			author,
			cid: original.cid,
			displayName: name.trim() || undefined,
			pronouns: pronouns.trim() || undefined,
			description: description || undefined,
			languages: languageChange ? [...languages] : undefined
		};

		try {
			const result = await procedure<update.UpdateProfileInput, update.UpdateProfileOutput>(
				update.UpdateProfileNsid,
				edit,
				AbortSignal.any([signal, AbortSignal.timeout(35_000)]),
				author
			);

			if (signal.aborted) return;

			if (
				!result.cid ||
				result.displayName !== edit.displayName ||
				result.pronouns !== edit.pronouns ||
				result.description !== edit.description ||
				(result.languages ?? []).join() !== (edit.languages ?? original.languages ?? []).join()
			) {
				throw new Error('Unconfirmed edit');
			}

			show(result);
			saved = true;
		} catch (cause) {
			if (signal.aborted) return;

			if (cause instanceof XrpcError && cause.error === 'ProfileConflict') {
				stale = true;
				message = 'Your profile changed elsewhere. Copy any unsaved text before reloading.';
			} else if (cause instanceof XrpcError && (cause.status === 401 || cause.status === 403)) {
				message = 'Check that you’re still signed in as the same player.';
			} else {
				message =
					'Could not confirm your changes. Reload your profile to check before trying again.';
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

{#if original}
	<fieldset disabled={busy}>
		<legend class="m-visually-hidden">Public profile</legend>
		<div class="pair">
			<div class="m-field__root">
				<label class="m-field__label" for="display-name">Display name</label>
				<div class="m-input__root">
					<input
						class="m-input__control"
						id="display-name"
						bind:value={name}
						dir="auto"
						aria-invalid={nameTooLong(name)}
					/>
				</div>
				{#if nameTooLong(name)}<span role="alert">Use up to 64 characters (640 bytes).</span>{/if}
			</div>
			<div class="m-field__root">
				<label class="m-field__label" for="pronouns">Pronouns</label>
				<div class="m-input__root">
					<input
						class="m-input__control"
						id="pronouns"
						bind:value={pronouns}
						dir="auto"
						aria-invalid={nameTooLong(pronouns)}
					/>
				</div>
				{#if nameTooLong(pronouns)}<span role="alert">Use up to 64 characters (640 bytes).</span
					>{/if}
			</div>
		</div>
		<div class="m-textarea__root">
			<label class="m-field__label" for="about">About you</label>
			<textarea
				class="m-textarea__control m-textarea__control--face_ui"
				id="about"
				rows="4"
				style="--rows: 4"
				bind:value={description}
				dir="auto"
				aria-describedby="about-count"
				aria-invalid={tooLong}></textarea>
			<div class="m-textarea__footer">
				<span class="m-textarea__counter" id="about-count" data-state={tooLong ? 'over' : 'ok'}
					>{count === null ? `${bytes} / 3000 bytes` : `${count} / 300`}</span
				>
				<span class="m-visually-hidden" role="status"
					>{count !== null && count >= 270 && !tooLong ? '30 characters or fewer left.' : ''}</span
				>
				{#if tooLong}<span role="alert">Use up to 300 characters (3,000 bytes).</span>{/if}
			</div>
		</div>
		<LanguagePicker
			label="Languages you read"
			pid="profile-languages"
			bind:value={languages}
			help="Choose up to eight, in order of preference."
		/>
		{#if languages.length > 8}<span role="alert">Keep up to eight languages.</span>{/if}
		<p id="visibility">
			<span class="m-icon" aria-hidden="true">public</span><span
				><strong>Your profile is public.</strong> Anyone can read and copy these details, even outside
				Motet. Your public characters also appear on your profile.</span
			>
		</p>
		<div class="actions">
			<button
				class="m-button m-button--variant_filled"
				type="button"
				disabled={!dirty || invalid || stale || busy}
				onclick={save}
				aria-describedby="visibility">Save profile</button
			>
			{#if original.cid && !stale}<a
					class="m-button m-button--variant_text"
					href={resolve('/profile/[author]', { author: encodeURIComponent(author) })}
					>View public profile</a
				>{/if}
		</div>
	</fieldset>
	{#if saved && !dirty}<p role="status">Profile saved. Changes may take a moment to appear.</p>{/if}
{:else if !message}
	<p role="status">Loading your profile…</p>
{/if}
{#if message}
	<p role="alert">{message}</p>
	<button
		class="m-button m-button--variant_outline"
		type="button"
		disabled={busy}
		onclick={() => load()}>Reload profile</button
	>
{/if}

<style>
	fieldset {
		display: grid;
		gap: 20px;
		min-width: 0;
		max-width: 560px;
		border: none;
		padding: 0;
		margin: 0;
	}
	.pair {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(200px, 100%), 1fr));
		gap: 16px;
	}
	#visibility,
	.actions {
		display: flex;
		gap: 8px;
	}
	.actions {
		flex-wrap: wrap;
	}
	#visibility {
		margin: 0;
		border-top: 1px solid var(--line);
		padding-top: 16px;
		color: var(--ink-muted);
	}
	strong {
		color: var(--ink);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
