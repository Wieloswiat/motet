<script lang="ts">
	import { beforeNavigate, replaceState } from '$app/navigation';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_beginworld as beginWorld,
		at_motet_pilot_finishworld as finishWorld,
		at_motet_pilot_getworld as getWorld
	} from '@motet/lexicons';
	import { onDestroy, onMount, tick } from 'svelte';
	import { procedure, query, XrpcError } from '#lib/api.js';
	import { didKey, generate, sign } from '#lib/owner-key/index.js';
	import WorldOwnerBackup from '#lib/components/WorldOwnerBackup.svelte';
	import { signGenesis } from '#lib/plc/index.js';
	import { world } from '#lib/motet/world.js';
	import MembersWorld from '#lib/world-creation/MembersWorld.svelte';
	import { consentHint, storedAttempt, type ConsentHint } from '#lib/world-creation/attempt.js';

	let {
		signedIn,
		worldHandleDomain,
		membersCapability,
		memberPlay = 'off'
	}: {
		signedIn: boolean;
		worldHandleDomain: string | null;
		membersCapability: 'off' | 'unavailable' | 'available';
		memberPlay?: 'off' | 'unavailable' | 'available';
	} = $props();

	let audience = $state<'anyone' | 'members'>('anyone');
	let members = $state<{ attempt: string | null; hint: ConsentHint } | null>(null);
	let membersCreated = $state(false);

	const title = $derived(
		signedIn && membersCapability === 'available' && members !== null && membersCreated
			? 'World created'
			: 'Start a World'
	);

	onMount(() => {
		const url = new URL(location.href);
		const attempt = storedAttempt();

		if (signedIn && membersCapability === 'available' && attempt !== null) {
			members = { attempt, hint: consentHint(url, attempt) };
		}

		if (url.searchParams.has('consentAttempt') || url.searchParams.has('consent')) {
			replaceState(resolve('/new-world'), page.state);
		}
	});

	const pageRef = { world: 'motet' };

	type Phase =
		| 'details'
		| 'creating'
		| 'creation-error'
		| 'backup'
		| 'publishing'
		| 'publication-error'
		| 'ready';

	type Attempt = {
		key: CryptoKeyPair;
		op: string;
		rotationKey: string;
		reservation?: beginWorld.BeginWorldOutput;
		finish?: finishWorld.FinishWorldInput;
		expectedDid?: string;
	};

	let phase = $state<Phase>('details');
	let name = $state('');
	let handle = $state('');
	let created = $state<finishWorld.FinishWorldOutput | null>(null);
	let busy = $state(false);
	let canEdit = $state(false);
	let message = $state('');
	let attempt = $state.raw<Attempt | null>(null);
	let disposed = false;
	let polling: AbortController | null = null;
	let stepCard = $state<HTMLElement | null>(null);

	function focusPhaseHeading(): void {
		void tick().then(() => {
			stepCard?.querySelector<HTMLElement>('h2')?.focus();
		});
	}

	onDestroy(() => {
		disposed = true;
		polling?.abort();
	});

	const currentStep = $derived(
		phase === 'backup'
			? 2
			: phase === 'publishing' || phase === 'publication-error' || phase === 'ready'
				? 3
				: 1
	);

	function creationError(error?: XrpcError): string {
		if (!canEdit) return 'We couldn’t confirm creation. Keep this page open and retry.';

		// AppView forwards handle failures as InvalidRequest. Map only known messages to help text.
		if (error?.error === 'InvalidRequest') {
			switch (error.message) {
				case 'handle is already in use or reserved':
					return 'That handle is taken. Edit the details to choose another.';
				case "handle is invalid or outside the tenor's configured domains":
					return worldHandleDomain
						? `Edit the details and enter a full handle ending in .${worldHandleDomain}, without an @.`
						: 'Edit the details and enter a full handle, without an @.';
				case 'World name exceeds 640 bytes':
					return 'Edit the details and choose a shorter World name.';
			}
		}

		return 'We couldn’t create your World. Retry or edit the details.';
	}

	async function createWorld(): Promise<void> {
		if (busy || (phase !== 'details' && phase !== 'creation-error')) return;

		busy = true;
		phase = 'creating';
		message = '';
		focusPhaseHeading();

		try {
			if (attempt === null) {
				const key = await generate();

				attempt = {
					key,
					op: crypto.randomUUID(),
					rotationKey: await didKey(key.publicKey)
				};

				if (disposed) return;
			}

			const current = attempt;

			if (current.reservation === undefined) {
				current.reservation = await procedure<
					beginWorld.BeginWorldInput,
					beginWorld.BeginWorldOutput
				>(beginWorld.BeginWorldNsid, {
					handle: handle.trim(),
					name: name.trim(),
					visibility: 'public',
					op: current.op,
					rotationKey: current.rotationKey
				});
			}

			if (disposed) return;

			if (current.finish === undefined) {
				const result = await signGenesis(
					current.reservation.operation,
					current.reservation.signingBytes,
					current.rotationKey,
					handle.trim(),
					current.reservation.tenorUrl,
					(bytes) => sign(current.key.privateKey, bytes)
				);

				current.expectedDid = result.did;
				current.finish = {
					reservation: current.reservation.reservation,
					signedOperation: result.signedOperation
				};
			}

			if (disposed) return;

			// Retrying this exact signed reservation is safe even if the first response was lost.
			const result = await procedure<finishWorld.FinishWorldInput, finishWorld.FinishWorldOutput>(
				finishWorld.FinishWorldNsid,
				current.finish
			);

			if (result.did !== current.expectedDid) {
				throw new Error('The returned World DID does not match the signed genesis.');
			}

			created = result;

			phase = 'backup';
			focusPhaseHeading();
		} catch (error) {
			canEdit = attempt?.finish === undefined;
			message = creationError(error instanceof XrpcError ? error : undefined);

			phase = 'creation-error';
			focusPhaseHeading();
		} finally {
			busy = false;
		}
	}

	function submitDetails(event: SubmitEvent): void {
		event.preventDefault();

		if (audience === 'members') {
			if (signedIn && membersCapability === 'available') members = { attempt: null, hint: null };

			return;
		}

		void createWorld();
	}

	function editDetails(): void {
		if (!canEdit || busy) return;

		attempt = null;
		message = '';
		phase = 'details';
		focusPhaseHeading();
	}

	async function waitForWorld(): Promise<void> {
		if (busy || created === null || (phase !== 'publishing' && phase !== 'publication-error'))
			return;

		busy = true;
		phase = 'publishing';
		message = '';
		const world = created;
		const deadline = Date.now() + 60_000;
		const controller = new AbortController();
		const timeout = window.setTimeout(() => controller.abort(), 60_000);

		const appviewFetch: typeof fetch = (input, init) =>
			fetch(input, { ...init, signal: controller.signal });

		polling = controller;

		try {
			while (!disposed && !controller.signal.aborted && Date.now() < deadline) {
				try {
					const result = await query<getWorld.GetWorldOutput>(appviewFetch, getWorld.GetWorldNsid, {
						actor: world.handle
					});

					if (result.did === world.did) {
						phase = 'ready';
						focusPhaseHeading();

						return;
					}
				} catch (cause) {
					if (!(cause instanceof XrpcError && cause.status === 404)) throw cause;
				}

				const remaining = deadline - Date.now();

				if (remaining > 0) {
					await new Promise<void>((resolve) =>
						window.setTimeout(resolve, Math.min(1_500, remaining))
					);
				}
			}

			if (!disposed) {
				message = 'Your World isn’t visible yet. Wait a moment and retry.';
				phase = 'publication-error';
				focusPhaseHeading();
			}
		} catch {
			if (!disposed) {
				message = 'Could not find your World yet. Your backup is safe. Wait a moment and retry.';
				phase = 'publication-error';
				focusPhaseHeading();
			}
		} finally {
			window.clearTimeout(timeout);
			polling = null;
			busy = false;
		}
	}

	async function backupVerified(): Promise<void> {
		attempt = null;
		phase = 'publishing';
		focusPhaseHeading();
		await waitForWorld();
	}

	function warnBeforeUnload(event: BeforeUnloadEvent): void {
		if ((attempt !== null || phase === 'creating') && phase !== 'ready') {
			event.preventDefault();
			event.returnValue = '';
		}
	}

	beforeNavigate(({ cancel, willUnload }) => {
		if (
			(attempt !== null || phase === 'creating') &&
			phase !== 'ready' &&
			!willUnload &&
			!window.confirm('Your recovery backup isn’t checked yet. Leave anyway?')
		) {
			cancel();
		}
	});
</script>

<svelte:window onbeforeunload={warnBeforeUnload} />
<svelte:head>
	<title>{title}</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<div class="cw-main" bind:this={stepCard}>
			<h1>{title}</h1>

			{#if signedIn && membersCapability === 'available' && members !== null}
				<MembersWorld
					{worldHandleDomain}
					{memberPlay}
					resumeAttempt={members.attempt}
					hint={members.hint}
					oncompletion={(complete) => (membersCreated = complete)}
					ondiscarded={() => {
						members = null;
						audience = 'anyone';
						focusPhaseHeading();
					}}
				/>
			{:else if !signedIn && phase === 'details'}
				<section class="cw-card" aria-labelledby="sign-in-heading">
					<h2 class="cw-h" id="sign-in-heading">Sign in to start a World</h2>
					<p class="cw-note">Your account will be the World’s first owner.</p>
					<a
						class="m-button m-button--variant_filled action"
						href={resolve('/sign-in?returnTo=%2Fnew-world')}>Sign in</a
					>
				</section>
			{:else}
				<div class="m-steps__root">
					<ol class="m-steps__list" aria-label="World setup progress">
						{#each ['The World', 'Backup', 'Ready'] as title, index (title)}
							<li
								class="m-steps__step"
								data-state={currentStep > index + 1
									? 'complete'
									: currentStep === index + 1
										? 'current'
										: 'upcoming'}
								aria-current={currentStep === index + 1 ? 'step' : undefined}
							>
								<span class="m-steps__marker" aria-hidden="true">{index + 1}</span>
								<span class="m-steps__text"><span class="m-steps__title">{title}</span></span>
							</li>
						{/each}
					</ol>
				</div>

				{#if phase === 'details'}
					<form
						class="cw-card m-vt-pane"
						aria-labelledby="world-details-heading"
						onsubmit={submitDetails}
					>
						<h2 class="cw-h" id="world-details-heading" tabindex="-1">The World</h2>
						{#if membersCapability === 'available'}
							<fieldset class="cw-audience" aria-describedby="world-audience-help">
								<legend class="m-field__label">Who can read scenes?</legend>
								<div class="m-segmented__root cw-audience-options">
									<label class="m-segmented__item cw-audience-option">
										<input
											class="cw-audience-control"
											type="radio"
											name="audience"
											value="anyone"
											bind:group={audience}
										/>
										<span>Anyone</span>
									</label>
									<label class="m-segmented__item cw-audience-option">
										<input
											class="cw-audience-control"
											type="radio"
											name="audience"
											value="members"
											bind:group={audience}
										/>
										<span>World members</span>
									</label>
								</div>
								{#if audience === 'members'}
									<p class="cw-note" id="world-audience-help">
										Only members can read the World’s scenes. People may still see that the World
										exists.
									</p>
								{:else}
									<p class="cw-note" id="world-audience-help">
										Anyone can read the World’s public scenes.
									</p>
								{/if}
							</fieldset>
						{:else if membersCapability === 'unavailable'}
							<p class="cw-note">Members-only setup is unavailable right now.</p>
						{/if}
						{#if membersCapability === 'available' && audience === 'members'}
							<button class="m-button m-button--variant_filled action" type="submit">
								Continue with World members
							</button>
						{:else}
							<div class="m-field__root">
								<label class="m-field__label" for="world-name">World name</label>
								<div class="m-input__root">
									<input
										class="m-input__control"
										id="world-name"
										type="text"
										bind:value={name}
										maxlength="640"
										disabled={attempt !== null}
										required
									/>
								</div>
							</div>
							<div class="m-field__root">
								<label class="m-field__label" for="world-handle">World handle</label>
								<div class="m-input__root">
									<input
										class="m-input__control"
										id="world-handle"
										type="text"
										bind:value={handle}
										placeholder={`your-world.${worldHandleDomain ?? 'example.com'}`}
										autocomplete="off"
										autocapitalize="none"
										disabled={attempt !== null}
										spellcheck="false"
										aria-describedby="world-handle-help"
										required
									/>
								</div>
								<p class="m-field__help" id="world-handle-help">
									{#if worldHandleDomain}
										Enter the full handle, ending in .{worldHandleDomain}.
									{:else}
										Enter the full handle, including its domain.
									{/if}
								</p>
							</div>
							<p class="cw-note">Visibility: Public</p>
							<div class="actions">
								<button
									class="m-button m-button--variant_filled"
									type="submit"
									disabled={busy || !name.trim() || !handle.trim()}>Create World</button
								>
							</div>
						{/if}
					</form>
				{:else if phase === 'creating'}
					<div class="cw-card" role="status">
						<h2 class="cw-h" tabindex="-1">Creating your World</h2>
						<p class="cw-note">Keep this page open.</p>
					</div>
				{:else if phase === 'creation-error'}
					<div class="cw-card">
						<h2 class="cw-h" tabindex="-1">Creation needs attention</h2>
						<p role="alert">{message}</p>
						<div class="actions">
							{#if canEdit}<button
									class="m-button m-button--variant_text"
									type="button"
									onclick={editDetails}>Edit details</button
								>{/if}
							<button
								class="m-button m-button--variant_filled"
								type="button"
								onclick={createWorld}
								disabled={busy}>Retry creation</button
							>
						</div>
					</div>
				{:else if phase === 'backup' && created !== null && attempt !== null}
					<section class="cw-card" aria-labelledby="backup-heading">
						<h2 class="cw-h" id="backup-heading" tabindex="-1">Save a recovery backup</h2>
						<WorldOwnerBackup
							key={attempt.key}
							worldDid={created.did}
							handle={created.handle}
							rotationKey={attempt.rotationKey}
							onverified={backupVerified}
						/>
					</section>
				{:else if phase === 'publishing'}
					<div class="cw-card" role="status">
						<h2 class="cw-h" tabindex="-1">Finding your World</h2>
						<p>This may take a moment.</p>
					</div>
				{:else if phase === 'publication-error'}
					<div class="cw-card">
						<h2 class="cw-h" tabindex="-1">Your World isn’t visible yet</h2>
						<p role="alert">{message}</p>
						<button
							class="m-button m-button--variant_filled action"
							type="button"
							onclick={waitForWorld}
							disabled={busy}>Retry</button
						>
					</div>
				{:else if phase === 'ready' && created !== null}
					<section class="cw-card" aria-labelledby="ready-heading">
						<h2 class="cw-h" id="ready-heading" tabindex="-1">World ready</h2>
						<p class="cw-note">@{created.handle}</p>
						<a
							class="m-button m-button--variant_filled action"
							href={resolve('/w/[world]', { world: created.handle })}>Go to World</a
						>
					</section>
				{/if}
			{/if}
		</div>
	</main>
</div>

<style>
	.cw-main {
		display: flex;
		flex-direction: column;
		gap: 20px;
		max-width: 720px;
	}
	.cw-main h1 {
		margin: 0;
		font: 600 28px/34px var(--font-ui);
	}
	.cw-main :global(.cw-card) {
		display: flex;
		flex-direction: column;
		gap: 20px;
		padding: 24px;
		background-color: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-xl);
		corner-shape: var(--corner-shape);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.cw-main :global(.cw-card p) {
		margin: 0;
	}
	.cw-main :global(.cw-h) {
		margin: 0;
		font: 600 22px/28px var(--font-ui);
	}
	.cw-main :global(.cw-note) {
		margin: 0;
		font-size: 13px;
		line-height: 18px;
		color: var(--ink-muted);
	}
	.cw-main :global(.actions) {
		display: flex;
		gap: 8px;
		justify-content: flex-end;
		flex-wrap: wrap;
		border-top: 1px solid var(--line);
		padding-top: 16px;
	}
	.cw-main :global(.action) {
		align-self: flex-start;
	}
	.cw-audience {
		margin: 0;
		padding: 0;
		border: 0;
	}
	.cw-audience-options {
		margin-block: 6px;
		max-width: 100%;
		flex-wrap: wrap;
	}
	.cw-audience-option:has(:checked) {
		color: var(--ink);
		background-color: var(--surface-raised);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.cw-audience-option:has(:focus-visible) {
		outline: 2px solid var(--focus);
		outline-offset: -2px;
	}
	.cw-audience-control {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
		margin: 0;
		opacity: 0;
		cursor: inherit;
	}
</style>
