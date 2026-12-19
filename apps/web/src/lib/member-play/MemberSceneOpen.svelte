<script lang="ts">
	import { resolve } from '$app/paths';
	import { onDestroy, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { openMemberScene, stageMemberScene, validDirectoryLabel } from './api.js';

	let { world, onrecheck }: { world: string; onrecheck: () => Promise<void> } = $props();
	let phase = $state<'closed' | 'draft' | 'review' | 'opened'>('closed');
	let title = $state('');
	let directoryLabel = $state('');
	let cast = $state('');
	let attempt = $state('');
	let busy = $state(false);
	let recheck = $state(false);
	let canView = $state(false);
	let message = $state('');
	let heading = $state<HTMLHeadingElement | null>(null);
	let active = true;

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

		busy = true;
		message = '';

		try {
			const members = [...new Set(cast.split(/\s+/).filter(Boolean))];
			const result = await stageMemberScene(world, sceneTitle, members, label || undefined);

			if (!active) return;

			if (!result.attempt) throw new Error('Unconfirmed scene draft');
			attempt = result.attempt;
			title = sceneTitle;
			directoryLabel = label;
			cast = '';
			show('review');
		} catch (error) {
			if (!active) return;
			message =
				error instanceof XrpcError && error.status === 400 && error.error === 'InvalidRequest'
					? 'Check the title, directory label and cast member DIDs.'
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
			const result = await openMemberScene(attempt);

			if (!active) return;

			if (result.opened !== true) throw new Error('Unconfirmed open');
			canView = result.continuation === 'selected' && result.pending?.status === 'selected';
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
		await onrecheck();
		busy = false;
	}
</script>

{#if phase === 'closed'}
	<button class="m-button m-button--variant_outline" type="button" onclick={() => show('draft')}>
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
			<form method="post" onsubmit={review}>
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
						All World members can see this label, even outside the cast. Use up to 80 characters.
						With more than one scene, only scenes with a unique, nonempty label can be selected
						here.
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
				<div class="m-field__root">
					<label class="m-field__label" for="member-scene-cast">Cast members (optional)</label>
					<p class="m-field__help" id="member-cast-help">
						Enter an account DID per line. You are included as the opener.
					</p>
					<textarea
						id="member-scene-cast"
						class="m-field__control"
						bind:value={cast}
						rows="3"
						maxlength="12000"
						autocomplete="off"
						spellcheck="false"
						aria-describedby="member-cast-help"
						disabled={busy}></textarea>
				</div>
				<div class="actions">
					<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
						>Review scene</button
					>
				</div>
			</form>
		{:else}
			<p class="scene-title">{title}</p>
			{#if phase === 'review'}
				<p>World members can read this scene.</p>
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
	form {
		display: grid;
		gap: 16px;
	}
	h3 {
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
