<script lang="ts">
	import { replaceState } from '$app/navigation';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_beginworld as beginWorld,
		at_motet_pilot_finishworld as finishWorld,
		type at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { onDestroy, onMount, tick, untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { didKey, generate, sign } from '#lib/owner-key/index.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import WorldOwnerBackup from '#lib/components/WorldOwnerBackup.svelte';
	import { signGenesis } from '#lib/plc/index.js';
	import { world } from '#lib/motet/world.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { validWorldHandle } from '#lib/motet/world-name.js';
	import Setup from '#lib/world-creation/Setup.svelte';
	import SetupPreview from '#lib/world-creation/SetupPreview.svelte';
	import SetupPublish from '#lib/world-creation/SetupPublish.svelte';
	import WorldLink from '#lib/world-creation/WorldLink.svelte';
	import PendingBackup from '#lib/world-creation/PendingBackup.svelte';
	import { guardOwnerKey } from '#lib/world-creation/guard.js';
	import {
		lastWorld,
		rememberWorld,
		trackDownload,
		type PublicWorld
	} from '#lib/world-creation/receipt.js';
	import MembersWorld from '#lib/world-creation/MembersWorld.svelte';
	import {
		consentHint,
		pausedAttempts,
		resumePausedAttempt,
		restoreOlderAttempt,
		storedAttempt,
		type ConsentHint
	} from '#lib/world-creation/attempt.js';

	let {
		actor,
		ownerHandle,
		worldHandleDomain,
		membersCapability,
		memberPlay = 'off',
		canManageWorlds
	}: {
		actor: string | null;
		ownerHandle?: string;
		worldHandleDomain: string | null;
		membersCapability: 'off' | 'unavailable' | 'available';
		memberPlay?: 'off' | 'unavailable' | 'available';
		/** Only `false` is a missing permission. Older AppViews omit it. */
		canManageWorlds?: boolean;
	} = $props();

	let audience = $state<'anyone' | 'members'>('anyone');

	// Decide before setup starts. A later session check must not replace a form in use.
	const startedWithoutPermission = untrack(() => canManageWorlds === false);

	// Members-only setup asks for its own approval.
	const needsPermission = $derived(
		startedWithoutPermission && canManageWorlds === false && audience === 'anyone'
	);

	let members = $state<{ attempt: string | null; hint: ConsentHint } | null>(null);
	let membersCreated = $state(false);
	let memberReturn = $state(false);
	let restoring = $state(false);
	let restoreFailed = $state(false);
	let paused = $state.raw<string[]>([]);

	async function restoreDraft(attempt?: string): Promise<void> {
		if (!actor || restoring || !confirmLeave()) return;
		restoring = true;
		restoreFailed = false;

		try {
			if (attempt) resumePausedAttempt(actor, attempt);
			const id = attempt ?? (await restoreOlderAttempt(actor));

			if (disposed) return;

			if (id) members = { attempt: id, hint: null };
			else restoreFailed = true;
		} catch {
			restoreFailed = true;
		} finally {
			restoring = false;
		}
	}

	let last = $state<PublicWorld | null>(null);

	onMount(() => {
		const url = new URL(location.href);
		const attempt = actor ? storedAttempt(actor) : null;

		if (actor) {
			last = lastWorld(actor);
			paused = pausedAttempts(actor);
		}

		if (actor && membersCapability === 'available' && attempt !== null) {
			members = { attempt, hint: consentHint(url, attempt) };
		}

		if (url.searchParams.has('consentAttempt') || url.searchParams.has('consent')) {
			memberReturn = attempt === null && memberPlay === 'available';
			replaceState(resolve('/new-world'), page.state);
		}
	});

	const pageRef = { world: 'motet' };

	type Phase =
		| 'details'
		| 'preparing'
		| 'preparation-error'
		| 'backup'
		| 'expired'
		| 'creating'
		| 'creation-error'
		| 'created';

	type Attempt = {
		key: CryptoKeyPair;
		op: string;
		rotationKey: string;
		reservation?: beginWorld.BeginWorldOutput;
	};

	type Signed = { did: string; expiresAt: number; input: finishWorld.FinishWorldInput };

	let phase = $state<Phase>('details');
	let details = $state<defs.Details>({ displayName: '', joinPolicy: 'invite', config: {} });
	const owner = $derived(validWorldHandle(ownerHandle) ? `@${ownerHandle}` : 'You');
	const name = $derived(details.displayName);
	let publication = $state.raw<defs.Details>();
	let confirmed = $state<boolean>();
	const pending = $derived(!!publication && confirmed === undefined);
	let input = $state('');
	let handle = $state('');
	let remembered = $state(false);
	let reminder = $state(false);
	let signed = $state.raw<Signed | null>(null);
	let created = $state<finishWorld.FinishWorldOutput | null>(null);
	const title = $derived(membersCreated || created ? 'World created' : 'Start a World');
	let message = $state('');
	let attempt = $state.raw<Attempt | null>(null);
	let disposed = false;
	let stepCard = $state<HTMLElement | null>(null);

	function focusPhaseHeading(): void {
		void tick().then(() => {
			(
				stepCard?.querySelector<HTMLElement>('h2[tabindex]') ?? stepCard?.querySelector('h1')
			)?.focus();
		});
	}

	onDestroy(() => {
		disposed = true;
	});

	let creatorDirty = $state(false);

	const confirmLeave = guardProse(
		() =>
			(phase === 'details' || phase === 'expired') &&
			!members &&
			!!(
				creatorDirty ||
				name ||
				input ||
				details.description ||
				details.joinPolicy !== 'invite' ||
				Object.values(details.config ?? {}).some(Boolean)
			)
	);

	guardOwnerKey(
		() => (phase === 'created' ? pending : phase !== 'details' && phase !== 'expired'),
		'Leaving now can interrupt setup. You won’t be able to retry this request. Leave anyway?'
	);

	function preparationError(error?: XrpcError): string {
		// AppView forwards handle failures as InvalidRequest. Map only known messages to help text.
		if (error?.error === 'InvalidRequest') {
			switch (error.message) {
				case 'handle is already in use or reserved':
					return 'That handle is taken. Edit the details to choose another.';
				case "handle is invalid or outside the tenor's configured domains":
					return worldHandleDomain
						? `Choose a different name before .${worldHandleDomain}.`
						: 'Enter a full handle, including the domain.';
				case 'World name exceeds 640 bytes':
					return 'Edit the details and choose a shorter World name.';
			}
		}

		return 'We couldn’t prepare your World. Retry or edit the details.';
	}

	async function prepareWorld(): Promise<void> {
		if (!actor || (phase !== 'details' && phase !== 'preparation-error')) return;

		phase = 'preparing';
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
				>(
					beginWorld.BeginWorldNsid,
					{
						handle,
						name: name.trim(),
						visibility: 'public',
						op: current.op,
						rotationKey: current.rotationKey
					},
					AbortSignal.timeout(35_000)
				);
			}

			if (disposed) return;

			const result = await signGenesis(
				current.reservation.operation,
				current.reservation.signingBytes,
				current.rotationKey,
				handle,
				current.reservation.tenorUrl,
				(bytes) => sign(current.key.privateKey, bytes)
			);

			if (disposed) return;

			signed = {
				did: result.did,
				expiresAt: current.reservation.expiresAt,
				input: {
					reservation: current.reservation.reservation,
					signedOperation: result.signedOperation
				}
			};
			current.reservation = undefined;
			phase = 'backup';
		} catch (error) {
			message = preparationError(error instanceof XrpcError ? error : undefined);
			phase = 'preparation-error';
		}

		focusPhaseHeading();
	}

	async function createWorld(): Promise<void> {
		if (!actor || !attempt || !signed || (phase !== 'backup' && phase !== 'creation-error')) return;

		// Once submitted, a signature may already be live even after the reservation deadline.
		if (phase === 'backup' && Date.now() >= signed.expiresAt * 1000) {
			message =
				'The reservation expired before creation. Return to the details to prepare a new key and save a new backup.';
			phase = 'expired';
			focusPhaseHeading();

			return;
		}

		phase = 'creating';
		focusPhaseHeading();
		// A lost reply can still leave a live World. Keep its public fingerprint for verification.
		reminder = trackDownload(actor, signed.did, attempt.rotationKey);

		try {
			const result = await procedure<finishWorld.FinishWorldInput, finishWorld.FinishWorldOutput>(
				finishWorld.FinishWorldNsid,
				signed.input,
				AbortSignal.timeout(35_000)
			);

			if (disposed) return;

			if (result.did !== signed.did || result.handle !== handle) {
				throw new Error('The World does not match the signed genesis.');
			}

			signed = null;
			created = result;
			remembered = rememberWorld(actor, result);
			phase = 'created';
		} catch {
			message = 'We couldn’t confirm creation. Keep this page open and retry the same request.';
			phase = 'creation-error';
		}

		focusPhaseHeading();
	}

	function editDetails(): void {
		if (phase !== 'preparation-error' && phase !== 'expired') return;

		attempt = null;
		signed = null;
		phase = 'details';
		focusPhaseHeading();
	}
</script>

<svelte:head>
	<title>{title}</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<div
			class="cw-main"
			class:wide={actor &&
				phase === 'details' &&
				!members &&
				audience === 'anyone' &&
				!needsPermission}
			bind:this={stepCard}
		>
			{#if phase === 'details' && !members}
				<a class="m-button m-button--variant_text m-button--size_sm action" href={resolve('/')}
					><span class="m-icon" aria-hidden="true">arrow_back</span>Home</a
				>
			{/if}
			<h1 tabindex="-1">{title}</h1>

			{#if actor && membersCapability === 'available' && members !== null}
				<MembersWorld
					{actor}
					{worldHandleDomain}
					{memberPlay}
					resumeAttempt={members.attempt}
					hint={members.hint}
					oncompletion={(complete) => (membersCreated = complete)}
					onexit={() => {
						members = null;
						paused = actor ? pausedAttempts(actor) : [];
						restoreFailed = false;
						audience = 'anyone';
						focusPhaseHeading();
					}}
				/>
			{:else if !actor && phase === 'details'}
				<section class="cw-card" aria-labelledby="sign-in-heading">
					<h2 class="cw-h" id="sign-in-heading">Sign in to start a World</h2>
					<p class="cw-note">Your account will be the World’s first owner.</p>
					<a
						class="m-button m-button--variant_filled action"
						href={resolve('/sign-in?returnTo=%2Fnew-world')}>Sign in</a
					>
				</section>
			{:else}
				{#if phase === 'details'}
					{#if memberReturn}
						<a class="m-button m-button--variant_outline action" href={resolve('/play/continue')}
							>Return to member scenes</a
						>
					{/if}
					{#if needsPermission && actor}
						<section class="cw-card" aria-labelledby="permission-heading">
							<h2 class="cw-h" id="permission-heading" tabindex="-1">Update your permissions</h2>
							<p>Motet needs your approval to save World settings.</p>
							<div class="actions">
								{#if membersCapability === 'available'}
									<button
										class="m-button m-button--variant_text"
										type="button"
										onclick={() => {
											audience = 'members';
											focusPhaseHeading();
										}}>Set up for World members</button
									>
								{/if}
								<RenewSession {actor} />
							</div>
						</section>
					{:else}
						<Setup
							domain={worldHandleDomain}
							bind:creatorDirty
							bind:details
							bind:input
							{owner}
							privateSetup={membersCapability === 'available' && audience === 'members'}
							onprepare={(value, settings) => {
								handle = value;
								publication = settings ? $state.snapshot(settings) : undefined;
								void prepareWorld();
							}}
						>
							{#if membersCapability === 'available'}
								<fieldset
									disabled={restoring}
									class="cw-audience"
									aria-describedby="world-audience-help"
								>
									<legend class="m-field__label">Who can read scenes?</legend>
									<div class="m-segmented__root cw-audience-options">
										<label class="m-segmented__item cw-audience-option">
											<input
												class="cw-audience-control"
												type="radio"
												name="audience"
												value="anyone"
												bind:group={audience}
												onchange={() => {
													if (startedWithoutPermission) focusPhaseHeading();
												}}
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
											The World’s identity is public. Only invited players can join. Scenes are for
											members only.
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
								<button
									class="m-button m-button--variant_filled action"
									type="button"
									disabled={restoring}
									onclick={() => {
										if (confirmLeave()) members = { attempt: null, hint: null };
									}}
								>
									Continue with World members
								</button>
								<button
									class="m-button m-button--variant_text action"
									type="button"
									disabled={restoring}
									onclick={() => restoreDraft()}
								>
									{restoring ? 'Checking…' : 'Restore an older draft from this tab'}
								</button>
								{#each paused as id, i (id)}
									<button
										class="m-button m-button--variant_outline action"
										type="button"
										disabled={restoring}
										onclick={() => restoreDraft(id)}>Check saved request {i + 1}</button
									>
								{/each}
								{#if restoreFailed}
									<p role="alert">
										We couldn’t restore a draft. Use the same account and tab that started it.
									</p>
								{/if}
							{:else if membersCapability !== 'available'}<p class="cw-note">
									Anyone can read these scenes.
								</p>{/if}
						</Setup>
					{/if}
					{#if actor && last && audience === 'anyone'}
						<section class="cw-card" aria-label="Last public World created here">
							<p class="cw-note">Last public World created here</p>
							<WorldLink world={last} />
							<PendingBackup {actor} world={last.did} />
						</section>
					{/if}
				{:else if phase === 'preparing' || phase === 'creating'}
					<div class="cw-card" role="status">
						<h2 class="cw-h" tabindex="-1">
							{phase === 'preparing' ? 'Preparing your World key' : 'Creating your World'}
						</h2>
						<p class="cw-note">Keep this page open.</p>
					</div>
				{:else if phase === 'backup' && attempt && signed}
					<section class="cw-card" aria-labelledby="backup-heading">
						<h2 class="cw-h" id="backup-heading" tabindex="-1">Save your World key</h2>
						<p><strong dir="auto">{name.trim()}</strong> · <bdi>@{handle}</bdi></p>
						<p class="cw-note">
							When you choose Create World, anyone can read its scenes.
							{#if publication}Your settings will be published next. Keep this page open for
								confirmation.{/if}
						</p>
						<WorldOwnerBackup
							key={attempt.key}
							worldDid={signed.did}
							{handle}
							rotationKey={attempt.rotationKey}
							onsaved={createWorld}
						/>
					</section>
				{:else if phase === 'preparation-error' || phase === 'creation-error' || phase === 'expired'}
					<div class="cw-card">
						<h2 class="cw-h" tabindex="-1">Creation needs attention</h2>
						<p role="alert">{message}</p>
						<div class="actions">
							{#if phase !== 'creation-error'}
								<button class="m-button m-button--variant_text" type="button" onclick={editDetails}
									>Edit details</button
								>
							{/if}
							{#if phase === 'preparation-error'}
								<button
									class="m-button m-button--variant_filled"
									type="button"
									onclick={prepareWorld}>Retry preparation</button
								>
							{:else if phase === 'creation-error'}
								<button
									class="m-button m-button--variant_filled"
									type="button"
									onclick={createWorld}>Retry creation</button
								>
							{/if}
						</div>
					</div>
				{:else if created && actor}
					<section class="cw-card" aria-label="Created World">
						{#if !pending && confirmed !== false}<SetupPreview {details} {owner} {handle} />{/if}
						<WorldLink world={created} ready={!pending} nextSteps />
						{#if publication && pending}
							<SetupPublish
								world={created.did}
								{actor}
								details={publication}
								onsettled={(saved) => {
									confirmed = saved;
								}}
							/>
						{:else if confirmed === true}
							<p role="status">World settings saved. Public pages may take a moment to update.</p>
						{:else if confirmed === false}
							<p role="status">World settings not confirmed. Check them in Manage.</p>
						{/if}
						{#if !remembered}<p class="cw-note">
								Save the World ID. This browser can’t keep your shortcut.
							</p>{/if}
						{#if !reminder && attempt}<p class="cw-note">
								This browser can’t save a reminder. Check the file here before leaving.
							</p>{/if}
						<PendingBackup
							{actor}
							world={created.did}
							{handle}
							key={attempt?.key}
							rotationKey={attempt?.rotationKey}
							onverified={() => {
								attempt = null;
							}}
						/>
					</section>
				{/if}
			{/if}
		</div>
	</main>
</div>

<style>
	.m-page__main {
		padding-top: 16px;
	}
	.cw-main > a:first-child {
		margin-bottom: -16px;
		margin-inline-start: -8px;
	}
	.cw-main {
		display: flex;
		flex-direction: column;
		gap: 20px;
		max-width: 620px;
		margin-inline: auto;
	}
	.cw-main.wide {
		max-width: 1140px;
	}
	.cw-main h1 {
		margin: 0;
		font: 600 28px/34px var(--font-ui);
	}
	.cw-main :global(.cw-card) {
		display: flex;
		flex-direction: column;
		gap: 20px;
		padding: clamp(16px, 4vw, 24px);
		overflow-wrap: anywhere;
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
		min-width: 0;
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
