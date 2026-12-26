<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onDestroy, onMount, untrack } from 'svelte';
	import {
		at_motet_pilot_openscene as scenes,
		at_motet_pilot_scene as record,
		type at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { browserAccounts, type Account } from '#lib/components/accounts.js';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import WordCount from '#lib/components/WordCount.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import SceneCast from '../SceneCast.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { byteLength } from '#lib/text.js';
	import { isSceneKey, type CastCharacter } from '../records.js';
	import OpeningPost from './OpeningPost.svelte';
	import type { PageData } from './$types';

	let { data, player }: { data: PageData; player: Account } = $props();
	const world = $derived(data.world.did);

	const locations = $derived(
		data.world.config?.locations?.filter((place) => !place.archived) ?? []
	);

	const arcs = $derived(data.world.config?.arcs?.filter((place) => !place.archived) ?? []);
	const prefs = localPreferences();
	let location = $state(untrack(() => locations.find((p) => p.id === data.location)?.id ?? ''));
	let arc = $state(untrack(() => arcs.find((p) => p.id === data.arc)?.id ?? ''));
	let title = $state('');
	let opening = $state('');
	let order = $state('ordered');
	let days = $state('7');
	let renew = $state(false);
	let cast = $state([untrack(() => player.did)]);
	let picker = $state<SceneCast>();
	let browsing = $state(false);
	let characters = $state<CastCharacter[]>([]);
	let message = $state('');
	let busy = $state(false);
	let attempt = $state.raw<scenes.OpenSceneInput>();
	let opened = $state('');
	let verified = $state(false);
	const archived = $derived(data.world.config?.archived === true);
	const disabled = $derived(archived || busy || !!attempt);
	const controller = new AbortController();
	const { signal } = controller;
	let accountVersion = 0;

	onMount(() => {
		const outcome = new URLSearchParams(window.location.search).get('renewal');
		renew = outcome !== null && ['cancelled', 'failed', 'changed', 'duplicate'].includes(outcome);
		window.addEventListener('motet:stale-account', () => accountVersion++, { signal });
	});

	onDestroy(() => controller.abort());

	guardProse(() => (!opened && !!attempt) || (!verified && !!opening.trim()));

	function scenePath(scene: string) {
		return resolve('/w/[world]/play/[scene]', {
			world: encodeURIComponent(world),
			scene: encodeURIComponent(scene)
		});
	}

	function name(did: string) {
		if (did === player.did) return player.handle === 'handle.invalid' ? 'You' : `@${player.handle}`;

		return did;
	}

	// Do not hand prose to an editor for a changed account, even after a successful open.
	async function verify(version: number) {
		busy = true;

		try {
			const [active] = await browserAccounts(signal);

			if (!signal.aborted && version === accountVersion && active?.did === player.did) {
				verified = true;
				message = '';

				return;
			}
		} catch {
			// The scene already exists. Only retry checking the author.
		} finally {
			busy = false;
		}

		message = 'Scene opened. Check your account to continue with the opening post.';
	}

	async function openScene(event: SubmitEvent) {
		event.preventDefault();

		if (busy || opened || signal.aborted) return;

		const retry = !!attempt;
		renew = false;

		if (!attempt) {
			if (archived || !picker?.includePlayer()) return;
			const text = title.trim();

			if (
				!text ||
				byteLength(text) > 1200 ||
				[...new Intl.Segmenter().segment(text)].length > 120
			) {
				message = 'Enter a scene title of up to 120 characters.';

				return;
			}

			if (byteLength(opening) > 65_536) {
				message = 'Shorten the opening post before continuing.';

				return;
			}

			attempt = {
				op: crypto.randomUUID(),
				world,
				title: text,
				location: locations.find((p) => p.id === location)?.id,
				arc: arcs.find((p) => p.id === arc)?.id,
				cast: [...cast],
				characters: characters.length ? characters.map(({ uri }) => uri) : undefined,
				turnDays: order === 'ordered' ? Number(days) : undefined
			};
		}

		busy = true;
		message = '';
		const version = accountVersion;

		try {
			const result = await procedure<scenes.OpenSceneInput, scenes.OpenSceneOutput>(
				scenes.OpenSceneNsid,
				attempt,
				AbortSignal.any([signal, AbortSignal.timeout(45_000)]),
				player.did
			);

			if (signal.aborted) return;

			if (
				!isSceneKey(result.scene) ||
				result.uri !== `at://${world}/${record.SceneNsid}/${result.scene}` ||
				!result.cid
			) {
				message =
					'Could not verify the new scene. Retry with the same details or check the scene list.';

				return;
			}

			opened = result.scene;

			if (opening.trim()) await verify(version);
			else await goto(scenePath(opened));
		} catch (error) {
			if (signal.aborted) return;

			if (opened) message = 'Scene opened. Use the link below to continue.';
			else if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') {
				renew = true;
				message = 'Update permissions to open a scene. Leaving will discard this form.';

				if (!retry) attempt = undefined;
			} else if (
				!retry &&
				attempt.characters?.length &&
				error instanceof XrpcError &&
				error.status === 409 &&
				error.error === 'CharacterCastUnavailable'
			) {
				attempt = undefined;
				message =
					'This World doesn’t support character assignments. Remove the characters to open with players only.';
			} else if (
				!retry &&
				attempt.turnDays &&
				error instanceof XrpcError &&
				error.status === 409 &&
				error.error === 'OrderedTurnsUnavailable'
			) {
				// A refusal on retry cannot rule out an earlier opening with a lost reply.
				attempt = undefined;
				message = 'This World doesn’t support turns. Choose Free to open without them.';
			} else if (!retry && error instanceof XrpcError && [400, 403, 404].includes(error.status)) {
				attempt = undefined;
				message =
					error.status === 403
						? 'You cannot open a scene in this World.'
						: 'Check the title and cast, then try again.';
			} else message = 'Could not confirm the scene. Retry with the same details.';
		} finally {
			busy = false;
		}
	}
</script>

{#snippet placeField(
	label: string,
	choices: defs.Place[],
	selected: string,
	change: (id: string) => void
)}
	{#if choices.length}
		{@const description = choices.find((p) => p.id === selected)?.description}
		<label class="m-field__root">
			<span class="m-field__label">{label}</span>
			<select
				class="m-field__control"
				{disabled}
				aria-label={label}
				value={selected}
				onchange={(event) => change(event.currentTarget.value)}
			>
				<option value="">No {label.toLowerCase()}</option>
				{#each choices as choice (choice.id)}
					<option value={choice.id}>{choice.name}</option>
				{/each}
			</select>
			{#if description}<span class="m-field__help">{description}</span>{/if}
		</label>
	{/if}
{/snippet}

{#if verified}
	<OpeningPost
		author={player.did}
		player={name(player.did)}
		{world}
		scene={opened}
		{opening}
		{characters}
		{title}
		{archived}
	/>
{:else if !archived || title || opening || attempt}
	<form onsubmit={openScene}>
		<div class="m-field__root">
			<label class="m-field__label" for="scene-title">Scene title</label>
			<div class="m-input__root">
				<input
					class="m-input__control"
					id="scene-title"
					bind:value={title}
					maxlength="1200"
					{disabled}
					required
				/>
			</div>
		</div>
		{#if locations.length || arcs.length}
			<div class="places">
				{@render placeField('Location', locations, location, (id) => (location = id))}
				{@render placeField('Arc', arcs, arc, (id) => (arc = id))}
			</div>
		{/if}
		<fieldset class="posting" {disabled}>
			<LocalChoice
				label="Posting"
				value={order}
				options={[
					['ordered', 'In order', 'format_list_numbered'],
					['free', 'Free', 'shuffle']
				]}
				choose={(value) => (order = value)}
			/>
			{#if order === 'ordered'}
				<LocalChoice
					label="Ask for a post within"
					value={days}
					options={[
						['3', '3 days'],
						['7', 'A week'],
						['14', 'Two weeks']
					]}
					choose={(value) => (days = value)}
				/>
				<p class="m-field__help">Turns follow the cast list. Players can still post out of turn.</p>
			{/if}
		</fieldset>
		<section class="cast" aria-labelledby="cast-heading">
			<h2 class="m-field__label" id="cast-heading">Cast</h2>
			<p class="m-field__help">
				The scene and cast are public. Only World members in the cast can post.
			</p>
			<SafetyReader actor={browsing ? player.did : undefined}>
				<SceneCast
					onbrowse={() => (browsing = true)}
					actor={player.did}
					{world}
					bind:characters
					reorderable={order === 'ordered'}
					bind:this={picker}
					bind:cast
					{name}
					{disabled}
				/>
			</SafetyReader>
		</section>
		<section class="m-composer__root m-marked" aria-label="Opening post">
			<div class="m-composer__head">
				<span class="m-icon" aria-hidden="true">forum</span>
				<label class="m-field__label" for="opening">Opening post</label>
				<span class="m-field__help">Optional</span>
			</div>
			<textarea
				class="m-composer__editor"
				id="opening"
				bind:value={opening}
				readonly={disabled}
				maxlength="65536"
				autocomplete="off"
				lang={prefs.writingLanguage || undefined}
				style:font-family={prefs.current.mono ? 'var(--font-mono)' : undefined}
				spellcheck={prefs.current.spellcheck}
				placeholder="Set the scene…"
				rows="5"></textarea>
			<div class="m-composer__foot">
				<span class="m-field__help">Choose a speaker and review before posting publicly.</span>
				{#if prefs.current.words}<WordCount body={opening} language={prefs.writingLanguage} />{/if}
			</div>
		</section>
		{#if message}<p role="alert">{message}</p>{/if}
		{#if renew}<RenewSession actor={player.did} disabled={busy} />{/if}
		{#if attempt && !opened}
			<p id="leaving-scene" class="m-field__help">
				The scene may already be open. Leaving won’t cancel it.
			</p>
		{/if}
		<div class="actions">
			{#if !opened}
				{#if !busy}
					<a
						class="m-button m-button--variant_text"
						aria-describedby={attempt ? 'leaving-scene' : undefined}
						href={resolve('/w/[world]/play', { world: encodeURIComponent(world) })}
						>{attempt ? 'Leave' : 'Cancel'}</a
					>
				{/if}
				{#if !archived || attempt}
					<button type="submit" class="m-button m-button--variant_filled" disabled={busy}>
						<span class="m-icon" aria-hidden="true">send</span>{busy
							? 'Opening scene…'
							: archived
								? 'Retry scene opening'
								: 'Open scene'}
					</button>
				{/if}
			{:else if opening.trim()}
				<button
					type="button"
					class="m-button m-button--variant_outline"
					disabled={busy}
					onclick={() => verify(accountVersion)}>Check account</button
				>
			{/if}
		</div>
	</form>
{/if}
{#if opened}
	<a class="m-button m-button--variant_filled" href={scenePath(opened)}>Go to scene</a>
{/if}

<style>
	form,
	.cast,
	.places {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
	}
	#scene-title {
		font: 18px var(--font-display);
	}
	.places {
		grid-template-columns: repeat(auto-fit, minmax(min(240px, 100%), 1fr));
		gap: 16px;
	}
	select,
	label {
		min-width: 0;
		max-width: 100%;
	}
	.cast {
		gap: 8px;
	}
	.posting {
		display: flex;
		align-items: start;
		flex-wrap: wrap;
		gap: 8px 24px;
		margin: 0;
		padding: 0;
		border: 0;
		min-width: 0;
	}
	.posting p {
		flex-basis: 100%;
	}
	.cast > :global(ul:not(.ordered)) {
		display: flex;
		flex-wrap: wrap;
		align-items: start;
		gap: 8px;
	}
	.cast > :global(ul > li) {
		min-height: 40px;
		max-width: 100%;
		padding: 4px 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-control);
		background: var(--surface-raised);
	}
	.cast h2,
	p {
		margin: 0;
	}
	.m-composer__editor {
		min-height: 160px;
	}
	.m-composer__head,
	.m-composer__foot {
		padding: 12px 16px;
		flex-wrap: wrap;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		justify-content: flex-end;
		padding-top: 16px;
		border-top: 1px solid var(--line);
	}
	a {
		justify-self: end;
	}
</style>
