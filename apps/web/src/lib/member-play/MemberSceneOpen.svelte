<script lang="ts">
	import { resolve } from '$app/paths';
	import { onDestroy, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import {
		isOpaqueMemberId,
		openMemberScene,
		stageMemberScene,
		validDirectoryLabel
	} from './api.js';
	import { opening } from './attempt.js';
	import { guardProse } from './leave.js';
	import CastPicker from './CastPicker.svelte';

	let {
		world,
		actor,
		onrecheck
	}: { world: string; actor: string; onrecheck: () => Promise<void> } = $props();

	let phase = $state<'closed' | 'draft' | 'review' | 'opened'>('closed');
	let title = $state('');
	let directoryLabel = $state('');
	let cast = $state<string[]>([]);
	let picker = $state<CastPicker>();
	let attempt = $state('');
	let busy = $state(false);
	let edited = $state(false);
	let recheck = $state(false);
	let canView = $state(false);
	let message = $state('');
	let heading = $state<HTMLHeadingElement | null>(null);
	let active = true;

	// The cast picker can still hold a player who isn't in the cast array yet.
	export const canLeave = guardProse(
		() => busy || phase === 'review' || (phase === 'draft' && edited)
	);

	export function isBusy(): boolean {
		return busy;
	}

	onDestroy(() => {
		active = false;
	});

	function show(next: typeof phase): void {
		phase = next;
		void tick().then(() => heading?.focus());
	}

	async function review(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (busy || phase !== 'draft') return;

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
			const members = cast.filter((member) => member !== actor);
			const result = await stageMemberScene(world, sceneTitle, members, label || undefined);

			if (!active) return;

			if (!result.attempt || !isOpaqueMemberId(result.attempt))
				throw new Error('Unconfirmed scene draft');
			attempt = result.attempt;
			title = sceneTitle;
			directoryLabel = label;
			show('review');
		} catch (error) {
			if (!active) return;
			message =
				error instanceof XrpcError && error.status === 400 && error.error === 'InvalidRequest'
					? 'Check the title, directory label and cast.'
					: 'We couldn’t prepare the scene. Try again.';
		} finally {
			busy = false;
		}
	}

	async function openScene(): Promise<void> {
		if (!attempt || busy || (phase !== 'review' && phase !== 'opened')) return;

		busy = true;
		recheck = false;
		message = '';

		try {
			const owner = actor;
			opening.write(owner, attempt);
			const result = await openMemberScene(attempt);

			if (!active || actor !== owner) return;

			if (result.opened !== true) throw new Error('Unconfirmed open');
			canView = result.continuation === 'selected' && result.pending?.status === 'selected';

			if (canView && opening.read(owner) === attempt) opening.write(owner, null);
			show('opened');
		} catch (error) {
			if (!active) return;

			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'WorldSceneOpenConsentRequired') {
				recheck = true;
				message = 'Check your World access before trying again.';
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

{#if phase === 'closed'}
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
				<fieldset disabled={busy}>
					<legend>Cast</legend>
					<p class="m-field__help">World members can read. Only cast members can post.</p>
					<CastPicker
						bind:this={picker}
						bind:cast
						{actor}
						disabled={busy}
						label="Cast members (optional)"
					/>
				</fieldset>
				<div class="actions">
					<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
						>Review scene</button
					>
				</div>
			</form>
		{:else}
			<p class="scene-title">{title}</p>
			{#if phase === 'review'}
				<p>World members can read. Cast members can post. Cast: {cast.length} including you.</p>
				{#if directoryLabel}<p class="scene-title">
						Label visible to all World members: <strong>{directoryLabel}</strong>
					</p>{/if}
			{/if}
			<div class="actions">
				{#if phase === 'review' || !canView}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={openScene}
						disabled={busy}
					>
						{phase === 'review' ? 'Open scene' : 'Check scene again'}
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
		{#if message}<p role="alert">{message}</p>{/if}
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
	.scene-title {
		overflow-wrap: anywhere;
	}
</style>
