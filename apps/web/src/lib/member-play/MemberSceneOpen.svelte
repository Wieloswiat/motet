<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, tick } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import { XrpcError } from '#lib/api.js';
	import {
		isOpaqueMemberId,
		openMemberScene,
		stageMemberScene,
		validDirectoryLabel
	} from './api.js';
	import { opening } from './attempt.js';
	import { guardProse } from './leave.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { changedChoices, memberCharacters, type CastChoice } from './characters.js';
	import CharacterList from './CharacterList.svelte';
	import CastPicker from './CastPicker.svelte';

	let {
		world,
		actor,
		onrecheck
	}: { world: string; actor: string; onrecheck: () => Promise<void> } = $props();

	let phase = $state<'closed' | 'draft' | 'review' | 'opened' | 'left'>('closed');
	let title = $state('');
	let directoryLabel = $state('');
	let cast = $state<string[]>([]);
	let choosing = $state(false);
	let roles = $state.raw<CastChoice[]>([]);
	let stale = $state.raw<string[]>([]);

	// Removing a character keeps its player. Their DID still came from the private directory.
	const directoryPlayers = new SvelteSet<string>();
	let accessGeneration = 0;
	let concealed = $state(false);
	let checking = $state(false);
	let attempted = $state(false);
	let renew = $state(false);
	let picker = $state<CastPicker>();
	let attempt = $state('');
	let busy = $state(false);
	let edited = $state(false);
	let checkCast = $state(false);
	let recheck = $state(false);
	let canView = $state(false);
	let message = $state('');
	let heading = $state<HTMLHeadingElement | null>(null);

	const signal = clearOnLeave(() => {
		phase = 'left';
		roles = [];
		directoryPlayers.clear();
		cast = [];
		title = '';
		directoryLabel = '';
	});

	// The cast picker can still hold a player who isn't in the cast array yet.
	export const canLeave = guardProse(
		() => busy || checking || phase === 'review' || (phase === 'draft' && edited)
	);

	export function isBusy(): boolean {
		return busy || checking;
	}

	function conceal() {
		accessGeneration++;
		choosing = false;
		concealed = roles.length > 0 || directoryPlayers.size > 0;
	}

	function directoryFailed(issue: string, needsRenewal: boolean) {
		if (!roles.length && !directoryPlayers.size) return;
		conceal();
		message = issue;
		renew = needsRenewal;
	}

	function updateCast(players: string[]) {
		if (concealed) return;

		for (const player of directoryPlayers)
			if (!players.includes(player)) directoryPlayers.delete(player);
		cast = players;
		roles = roles.filter(({ author }) => players.includes(author));
	}

	function addRole(entry: CastChoice) {
		if (busy || concealed || signal.aborted) return;
		const index = roles.findIndex(({ id }) => id === entry.id);

		if (index >= 0) {
			if (roles[index].author !== entry.author) return;
			roles = roles.with(index, entry);
			stale = stale.filter((id) => id !== entry.id);
			message = '';

			return;
		}

		const join = !cast.includes(entry.author);

		if (roles.length >= 100 || (join && cast.length >= 100)) {
			message = 'A scene can have at most 100 players and 100 characters.';

			return;
		}

		if (join) {
			directoryPlayers.add(entry.author);
			cast = [...cast, entry.author];
		}

		roles = [...roles, entry];
		edited = true;
		message = '';
	}

	function show(next: typeof phase): void {
		phase = next;
		void tick().then(() => heading?.focus());
	}

	function edit() {
		if (busy || attempted || phase !== 'review') return;
		attempt = '';
		message = '';
		show('draft');
	}

	function abandonOpening() {
		if (busy || !checkCast || phase !== 'review') return;

		if (
			!window.confirm(
				'Stop checking this opening? A late result could still open the scene. Check your scenes and cancel any pending request before opening another.'
			)
		)
			return;

		if (opening.read(actor) === attempt) opening.write(actor, null);
		checkCast = false;
		attempted = false;
		edit();
	}

	async function checkRoles(): Promise<boolean> {
		if (checking || signal.aborted || attempted || document.hidden) return false;
		const generation = accessGeneration;
		checking = true;
		choosing = false;
		message = '';
		renew = false;

		try {
			if (!roles.length) {
				// No remaining selections means changedChoices wouldn't check access.
				const page = await memberCharacters({ action: 'list', world, actor }, signal);

				if (!page.owner || page.archived) throw new Error('Cannot open a scene');
			}

			const changed = await changedChoices(world, actor, roles, signal);

			if (signal.aborted || document.hidden || generation !== accessGeneration) return false;
			stale = changed;
			concealed = false;

			if (!stale.length) return true;
			message =
				'A character changed or is no longer available. Choose the updated character or remove the selection.';
		} catch (error) {
			if (signal.aborted) return false;
			concealed = true;
			renew = error instanceof XrpcError && error.error === 'OAuthSessionRequired';
			message = 'Couldn’t verify the selected characters. Check your World access and try again.';
		} finally {
			checking = false;
		}

		return false;
	}

	async function review(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (busy || checking || concealed || signal.aborted || phase !== 'draft') return;

		const sceneTitle = title.trim();

		if (!sceneTitle) {
			message = 'Enter a scene title.';

			return;
		}

		const label = directoryLabel.trim();

		if (directoryLabel && !validDirectoryLabel(label)) {
			message = 'Use 1–80 characters for the directory label or leave it empty.';

			return;
		}

		if (!picker?.includePlayer()) return;
		busy = true;
		message = '';

		try {
			if (roles.length && !(await checkRoles())) return;
			const members = cast.filter((member) => member !== actor);
			const selected = roles.map(({ id, revision }) => ({ id, revision }));

			const result = await stageMemberScene(
				actor,
				world,
				sceneTitle,
				members,
				label || undefined,
				selected.length ? selected : undefined
			);

			if (signal.aborted) return;

			if (!result.attempt || !isOpaqueMemberId(result.attempt))
				throw new Error('Unconfirmed scene draft');
			attempt = result.attempt;
			title = sceneTitle;
			directoryLabel = label;
			show('review');
		} catch (error) {
			if (signal.aborted) return;
			conceal();
			message =
				error instanceof XrpcError && error.status === 400 && error.error === 'InvalidRequest'
					? 'Check the title, directory label and cast.'
					: 'We couldn’t prepare the scene. Try again.';
		} finally {
			busy = false;
		}
	}

	async function openScene(): Promise<void> {
		if (
			!attempt ||
			busy ||
			checking ||
			signal.aborted ||
			(phase !== 'review' && phase !== 'opened')
		)
			return;

		if (!attempted && (concealed || (roles.length && stale.length))) return;

		busy = true;
		recheck = false;
		checkCast = false;
		renew = false;
		const firstAttempt = !attempted;
		attempted = true;
		message = '';

		try {
			const owner = actor;
			opening.write(owner, attempt);
			const result = await openMemberScene(actor, attempt);

			if (signal.aborted || actor !== owner) return;

			if (result.opened !== true) throw new Error('Unconfirmed open');
			canView = result.continuation === 'selected' && result.pending?.status === 'selected';

			if (canView && opening.read(owner) === attempt) opening.write(owner, null);
			show('opened');
		} catch (error) {
			if (signal.aborted) return;

			conceal();
			const code = error instanceof XrpcError ? error.error : '';

			// A refusal on retry cannot settle an earlier lost reply.
			checkCast =
				firstAttempt &&
				roles.length > 0 &&
				error instanceof XrpcError &&
				((code === 'Conflict' && error.status === 409) ||
					(code === 'NotSupported' && error.status === 501));

			if (code === 'WorldSceneOpenConsentRequired') {
				recheck = true;
				message = 'Check your World access before trying again.';
			} else if (code === 'OAuthSessionRequired') {
				renew = true;
				message =
					'Update permissions to open scenes with characters. Check member access before trying again.';
			} else if (code === 'NotSupported') {
				message =
					'This World host doesn’t support scenes with characters. Check member access before starting another scene.';
			} else if (roles.length && (code === 'Conflict' || code === 'NotFound')) {
				message =
					'A character or its player may have changed. Check member access in another tab before choosing the cast again.';
			} else if (code === 'AuthRequired') {
				message = 'Check your account before retrying this opening.';
			} else if (code === 'Forbidden') {
				message = 'This account does not have permission to open a scene here.';
			} else if (code === 'ContinuationInUse') {
				message = 'Finish or cancel your other member access request before trying again.';
			} else {
				message = 'We couldn’t confirm the scene. Retry this same request.';
			}
		} finally {
			busy = false;
		}
	}

	async function checkAgain(): Promise<void> {
		if (busy || !recheck) return;

		busy = true;

		try {
			await onrecheck();
		} finally {
			busy = false;
		}
	}
</script>

{#snippet names()}
	<ul aria-label="Selected characters">
		{#each roles as role (role.id)}
			{@const label = stale.includes(role.id) ? 'Changed or unavailable' : role.name}
			<li>
				<span
					><strong><bdi>{label}</bdi></strong> ·
					<bdi>{role.author === actor ? 'You' : role.author}</bdi></span
				>
				{#if phase === 'draft'}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						aria-label={`Remove ${label}`}
						onclick={() => (roles = roles.filter(({ id }) => id !== role.id))}>Remove</button
					>
				{/if}
			</li>
		{/each}
	</ul>
{/snippet}

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(conceal);
	}}
/>

{#if phase === 'left'}
	<p>Reload to check your account.</p>
{:else if phase === 'closed'}
	<button
		class="m-button m-button--variant_outline"
		type="button"
		onclick={() => {
			cast = [actor];
			show('draft');
		}}
	>
		Open a scene
	</button>
{:else}
	<section aria-labelledby="member-open-heading" class="scene-form">
		<h3 id="member-open-heading" tabindex="-1" bind:this={heading}>
			{phase === 'draft'
				? 'Open a scene'
				: phase === 'review'
					? 'Review your scene'
					: 'Scene opened'}
		</h3>
		{#if phase === 'draft'}
			<form method="post" onsubmit={review} oninput={() => (edited = true)}>
				<div class="m-field__root">
					<label class="m-field__label" for="member-scene-title">Scene title</label>
					<div class="m-input__root">
						<input
							id="member-scene-title"
							class="m-input__control"
							bind:value={title}
							maxlength="1200"
							autocomplete="off"
							required
							disabled={busy}
						/>
					</div>
				</div>
				<div class="m-field__root">
					<label class="m-field__label" for="member-scene-label">Directory label (optional)</label>
					<p class="m-field__help" id="member-label-help">
						Visible to all World members. If you have multiple scenes, only unique labels (up to 80
						characters) appear in the list.
					</p>
					<div class="m-input__root">
						<input
							id="member-scene-label"
							class="m-input__control"
							bind:value={directoryLabel}
							aria-describedby="member-label-help"
							autocomplete="off"
							spellcheck="false"
							disabled={busy}
						/>
					</div>
				</div>
				<fieldset disabled={busy || checking}>
					<legend>Cast</legend>
					<p class="m-field__help">
						World members can read. Only the cast can post. The cast and character assignments are
						fixed when you open the scene.
					</p>
					<button
						type="button"
						class="m-button m-button--variant_outline"
						aria-expanded={choosing}
						disabled={concealed}
						onclick={() => (choosing = !choosing)}
					>
						{choosing ? 'Hide characters' : 'Choose characters'}
					</button>
					{#if choosing}
						<p class="m-field__help">Choosing a character adds their player to the cast.</p>
						<CharacterList
							{actor}
							{world}
							disabled={busy}
							selected={roles}
							onselect={addRole}
							onfailure={directoryFailed}
						/>
					{/if}
					{#if roles.length && !concealed}
						{@render names()}
						<p class="m-field__help">
							Removing a character keeps their player in the cast. Removing a player removes all
							their characters.
						</p>
					{/if}
					<CastPicker
						bind:this={picker}
						bind:cast={() => (concealed ? [] : cast), updateCast}
						{actor}
						disabled={busy || concealed}
						label="Cast members (optional)"
					/>
				</fieldset>
				<div class="actions">
					<button
						class="m-button m-button--variant_filled"
						type="submit"
						disabled={busy || concealed || checking}>Review scene</button
					>
				</div>
			</form>
		{:else}
			<p class="scene-title">{title}</p>
			{#if phase === 'review'}
				<p>World members can read. Cast members can post. Cast: {cast.length} including you.</p>
				{#if roles.length && !concealed}
					{@render names()}
					<p class="m-field__help">
						For in-character posts, players must use an assigned character if they have one. Others
						can narrate freely. These names stay even if a sheet changes or is removed.
					</p>
				{/if}
				{#if directoryLabel}<p class="scene-title">
						Label visible to all World members: <strong>{directoryLabel}</strong>
					</p>{/if}
			{/if}
			<div class="actions">
				{#if phase === 'review' && !attempted}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						disabled={busy || checking}
						onclick={edit}>Edit scene</button
					>
				{/if}
				{#if !canView && (attempted || (!concealed && (!roles.length || !stale.length)))}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={openScene}
						disabled={busy}
					>
						{phase === 'opened'
							? 'Check scene again'
							: attempted
								? 'Retry the same opening'
								: 'Open scene'}
					</button>
				{/if}
				{#if canView}
					<a
						class="m-button m-button--variant_filled"
						href={resolve('/play/continue')}
						data-sveltekit-reload>Continue to scene</a
					>
				{:else if phase === 'opened'}
					<p>We couldn’t get the scene ready to view. Check again.</p>
				{/if}
			</div>
		{/if}
		{#if checking}
			<p role="status">Checking selected characters…</p>
		{:else if concealed && !attempted && !busy}
			<button class="m-button m-button--variant_outline" type="button" onclick={checkRoles}
				>{roles.length ? 'Check selected characters' : 'Check cast access'}</button
			>
		{/if}
		{#if message}<p role="alert">{message}</p>{/if}
		{#if renew}<RenewSession {actor} disabled={busy || checking} />{/if}
		{#if attempted && phase === 'review' && !busy}
			<a
				class="m-button m-button--variant_text"
				href={resolve('/play/continue')}
				target="_blank"
				rel="noopener noreferrer"
				data-sveltekit-reload>Check member access in another tab</a
			>
		{/if}
		{#if checkCast}
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={busy}
				onclick={abandonOpening}>Stop checking and edit cast</button
			>
		{/if}
		{#if recheck}
			<button
				class="m-button m-button--variant_text"
				type="button"
				onclick={checkAgain}
				disabled={busy}>Check World access again</button
			>
		{/if}
	</section>
{/if}

<style>
	.scene-form,
	form,
	fieldset {
		width: 100%;
		min-width: 0;
		grid-template-columns: minmax(0, 1fr);
		display: grid;
		gap: 16px;
	}
	h3,
	legend {
		margin: 0;
		font: 600 18px/24px var(--font-ui);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 8px;
	}
	ul {
		margin: 0;
		padding: 0;
	}
	li {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding-block: 4px;
		font-size: 14px;
		overflow-wrap: anywhere;
	}
	.scene-title {
		overflow-wrap: anywhere;
	}
</style>
