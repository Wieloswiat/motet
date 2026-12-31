<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { guardOwnerKey } from './guard.js';
	import WorldDetails from './WorldDetails.svelte';
	import { flushSync, onDestroy, onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import Membership from '#lib/components/Membership.svelte';
	import WorldOwnerBackup from '#lib/components/WorldOwnerBackup.svelte';
	import { followMemberConsent } from '#lib/member-play/api.js';
	import MemberSceneOpen from '#lib/member-play/MemberSceneOpen.svelte';
	import type MemberCharacters from '#lib/member-play/MemberCharacters.svelte';
	import type WorldManager from '#lib/world-management/WorldManager.svelte';
	import { didKey, generate, sign } from '#lib/owner-key/index.js';
	import { signGenesis } from '#lib/plc/index.js';
	import { forgetAttempt, keepAttempt, pauseAttempt, type ConsentHint } from './attempt.js';
	import {
		finishMembersWorld,
		membersWorldStatus,
		reenterMembersWorld,
		stageMembersWorld,
		type AttemptStatus
	} from './members-world-api.js';

	let {
		actor,
		worldHandleDomain,
		memberPlay,
		resumeAttempt,
		hint,
		oncompletion,
		onexit
	}: {
		actor: string;
		worldHandleDomain: string | null;
		memberPlay: 'off' | 'unavailable' | 'available';
		resumeAttempt: string | null;
		hint: ConsentHint;
		oncompletion: (complete: boolean) => void;
		onexit: () => void;
	} = $props();

	type View =
		| 'checking'
		| 'prepare'
		| 'details'
		| 'backup'
		| 'approval'
		| 'finish'
		| 'uncertain'
		| 'created'
		| 'member'
		| 'unsaved'
		| 'unavailable'
		| 'expired';

	type Signed = Awaited<ReturnType<typeof signGenesis>>;

	type Draft = { key: CryptoKeyPair; rotationKey: string; handle: string; name: string };

	type Backup = { draft: Draft; signed: Signed };

	let view = $state<View>('checking');
	let attempt = $state('');

	let draft = $state.raw<Draft | null>(null);
	let backup = $state.raw<Backup | null>(null);
	let verified = $state.raw<Signed | null>(null);
	let memberHandle = $state('');
	let memberDid = $state('');
	let invitationActor = $state('');
	let panel = $state<'sheet' | 'characters'>();
	let manager = $state<WorldManager>();
	let sheets = $state<MemberCharacters>();
	let scene = $state<MemberSceneOpen>();
	let accessVersion = 0;
	const player = $derived(page.data.session);
	const invitations = $derived(invitationActor === actor);
	let busy = $state(false);
	let message = $state('');
	let heading = $state<HTMLHeadingElement | null>(null);
	let approvalNeeded = $state(false);
	let prepareAccepted = false;
	let active = true;

	const unsavedKey = $derived(draft !== null || backup !== null || verified !== null);

	const titles: Record<Exclude<View, 'member'>, string> = {
		checking: 'Checking your progress',
		prepare: 'Ask your account provider',
		details: 'Name your World',
		backup: 'Save a recovery backup',
		approval: 'Your backup is checked',
		finish: 'Finish creating your World',
		uncertain: 'We haven’t confirmed creation',
		created: 'Check your access',
		unsaved: 'This draft can’t be continued here',
		unavailable: 'We couldn’t check your progress',
		expired: 'This draft is no longer available'
	};

	function show(next: View): void {
		view = next;
		oncompletion(next === 'created' || next === 'member');
		void tick().then(() => heading?.focus());
	}

	function discardLocalKey(): void {
		draft = null;
		backup = null;
		verified = null;
	}

	onMount(() => {
		attempt = resumeAttempt ?? '';
		message =
			hint === 'denied'
				? 'You didn’t approve the request. You can try again.'
				: hint === 'retry'
					? 'Approval didn’t complete. You can try again.'
					: '';

		if (resumeAttempt === null) void run(prepare);
		else void run(restore, message);

		const controller = new AbortController();
		const { signal } = controller;
		window.addEventListener('motet:stale-account', () => hideMember(true), { signal });
		window.addEventListener('motet:leaving-account', () => hideMember(), { signal });

		return () => controller.abort();
	});

	onDestroy(() => {
		active = false;
		discardLocalKey();
	});

	guardOwnerKey(() => unsavedKey, 'Your draft isn’t ready to leave. Leave anyway?');

	async function run(action: () => Promise<void>, notice = ''): Promise<void> {
		if (busy || !active) return;

		busy = true;
		message = notice;

		try {
			await action();
		} catch {
			if (active) message = 'We couldn’t complete that step. Try again.';
		} finally {
			if (active) busy = false;
		}
	}

	function followApproval(authorizeUrl: string | undefined): boolean {
		return active && followMemberConsent(authorizeUrl);
	}

	function applyStatus(status: AttemptStatus): void {
		if (!active) return;

		if (status.attempt !== attempt) throw new Error('Unexpected attempt receipt');

		switch (status.phase) {
			case 'preparing':
				// The hint only reveals the form. Reserve checks the provider’s grant.
				show(prepareAccepted || hint === 'granted' ? 'details' : 'prepare');
				break;
			case 'reserving':
			case 'reserved':
				show('unsaved');
				break;
			case 'staged':
			case 'finishing':
				discardLocalKey();
				show(status.phase === 'staged' ? 'finish' : 'uncertain');
				break;
			case 'created':
				if (status.world?.sceneRead !== 'membersOnly')
					throw new Error('Expected members-only receipt');
				discardLocalKey();
				show('created');
				break;
			case 'abandoned':
				show('expired');
				break;
			default:
				throw new Error('Unexpected attempt phase');
		}
	}

	async function restore(): Promise<void> {
		try {
			applyStatus(await membersWorldStatus(actor, attempt));
		} catch (error) {
			if (!active) return;

			show(
				error instanceof XrpcError && error.error === 'WorldDraftExpired'
					? 'expired'
					: 'unavailable'
			);
		}
	}

	async function prepare(): Promise<void> {
		show('prepare');

		if (!attempt) {
			const id = crypto.randomUUID();

			try {
				keepAttempt(actor, id);
			} catch {
				message = 'This tab can’t keep your progress. Allow site storage before continuing.';

				return;
			}

			attempt = id;
		}

		const reply = await stageMembersWorld({ action: 'prepare', attempt });

		if (followApproval(reply.authorizeUrl)) return;

		prepareAccepted = true;
		approvalNeeded = false;
		await restore();
	}

	function retryReservation(): void {
		const current = draft;

		if (current) void run(() => reserve(current.handle, current.name));
	}

	async function reserve(handle: string, name: string): Promise<void> {
		if (draft === null) {
			const key = await generate();
			const rotationKey = await didKey(key.publicKey);

			if (!active) return;

			draft = { key, rotationKey, handle, name };
		}

		const local = draft;

		try {
			const reservation = await stageMembersWorld({
				action: 'reserve',
				attempt,
				draft: { handle: local.handle, name: local.name, rotationKey: local.rotationKey }
			});

			if (
				reservation.attempt !== attempt ||
				reservation.phase !== 'reserved' ||
				!reservation.reservation ||
				!reservation.signingBytes ||
				!reservation.tenorUrl ||
				reservation.operation === undefined
			)
				throw new Error('Unexpected reservation');

			const signed = await signGenesis(
				reservation.operation,
				reservation.signingBytes,
				local.rotationKey,
				local.handle,
				reservation.tenorUrl,
				(bytes) => sign(local.key.privateKey, bytes)
			);

			if (!active) return;

			backup = { draft: local, signed };
			draft = null;
			show('backup');
		} catch (error) {
			if (active && error instanceof XrpcError && error.error === 'WorldConsentRequired') {
				discardLocalKey();
				show('unsaved');
				message =
					'Account approval is no longer available for this draft. Start again after discarding it.';

				return;
			}

			throw error;
		}
	}

	function backupVerified(): void {
		if (backup === null) return;

		verified = backup.signed;
		backup = null;
		show('approval');
	}

	async function approve(): Promise<void> {
		const reply = await stageMembersWorld({
			action: 'manage',
			attempt,
			signedOperation: verified?.signedOperation
		});

		const status = await membersWorldStatus(actor, attempt);

		if (!active) return;

		if (!['staged', 'finishing', 'created'].includes(status.phase))
			throw new Error('Unconfirmed staging');

		approvalNeeded = false;
		applyStatus(status);
		followApproval(reply.authorizeUrl);
	}

	async function finish(): Promise<void> {
		try {
			applyStatus(await finishMembersWorld(attempt));
		} catch (error) {
			if (!active) return;

			if (error instanceof XrpcError && error.error === 'WorldConsentRequired') {
				approvalNeeded = true;
				message = 'Approve the request with your account provider before finishing.';

				return;
			}

			await restore();

			if (view !== 'created') message = 'We couldn’t confirm creation. Retry this same request.';
		}
	}

	function hideMember(keepDraft = false) {
		accessVersion++;

		if (view !== 'member') return;
		flushSync(() => {
			memberHandle = '';
			invitationActor = '';

			// The paused editor checks the same account and current membership before recovery.
			if (keepDraft && sheets?.suspend()) return;
			panel = undefined;
			memberDid = '';
			show('created');
		});
	}

	function openPanel(next: 'sheet' | 'characters') {
		if (busy || scene?.isBusy() || (scene && !scene.canLeave())) return;
		panel = next;
		message = '';
		heading?.focus();
	}

	function backToWorld() {
		if (manager && !manager.canLeave()) return;
		panel = undefined;
		show(memberHandle ? 'member' : 'created');
	}

	async function enter(): Promise<void> {
		const version = accessVersion;
		const status = await membersWorldStatus(actor, attempt);
		const world = status.world;

		if (!active || version !== accessVersion) return;

		if (
			status.attempt !== attempt ||
			status.phase !== 'created' ||
			world?.sceneRead !== 'membersOnly'
		)
			throw new Error('World receipt unavailable');

		const result = await reenterMembersWorld(world.did);

		if (!active || version !== accessVersion || followApproval(result.authorizeUrl)) return;

		if (
			result.access !== 'member' ||
			result.sceneRead !== 'membersOnly' ||
			result.did !== world.did ||
			result.handle !== world.handle
		) {
			message = 'We couldn’t confirm that you can enter. Try opening the World again.';

			return;
		}

		memberHandle = world.handle;
		memberDid = world.did;
		show('member');
	}

	async function discard(): Promise<void> {
		if (view !== 'expired') {
			const result = await stageMembersWorld({ action: 'cancel', attempt });

			if (result.attempt !== attempt || result.phase !== 'abandoned')
				throw new Error('Draft still active');
		}

		if (!active) return;

		leaveSetup();
	}

	function setAside(): void {
		try {
			pauseAttempt(actor, attempt);
		} catch {
			message = 'This tab couldn’t keep the request. Stay here to check it again.';

			return;
		}

		onexit();
	}

	function leaveSetup(): void {
		forgetAttempt(actor, attempt);
		discardLocalKey();
		oncompletion(false);
		onexit();
	}
</script>

<svelte:window onpagehide={() => hideMember(true)} />

<section class="cw-card" aria-labelledby="members-world-heading">
	<h2 class="cw-h" id="members-world-heading" tabindex="-1" bind:this={heading}>
		{view === 'member' ? (memberHandle ? `@${memberHandle}` : 'World members') : titles[view]}
	</h2>
	{#if view === 'checking'}
		<p role="status">This may take a moment.</p>
	{:else if view === 'prepare'}
		<p>First, ask your account provider to let Motet set up a World for its members.</p>
		<button
			class="m-button m-button--variant_filled action"
			type="button"
			disabled={busy}
			onclick={() => run(prepare)}>Continue with your account</button
		>
	{:else if view === 'details'}
		{#if draft}
			<p>@{draft.handle}</p>
			<button
				class="m-button m-button--variant_filled action"
				type="button"
				disabled={busy}
				onclick={retryReservation}>Retry</button
			>
		{:else}
			<WorldDetails
				domain={worldHandleDomain}
				{busy}
				button="Continue to backup"
				oncreate={(handle, name) => run(() => reserve(handle, name))}
			/>
		{/if}
	{:else if view === 'backup' && backup !== null}
		<WorldOwnerBackup
			key={backup.draft.key}
			worldDid={backup.signed.did}
			handle={backup.draft.handle}
			rotationKey={backup.draft.rotationKey}
			onverified={backupVerified}
		/>
	{:else if view === 'approval'}
		<p>
			Keep your backup and passphrase safe. Ask your account provider to approve this World before
			finishing.
		</p>
		<button
			class="m-button m-button--variant_filled action"
			type="button"
			disabled={busy}
			onclick={() => run(approve)}
		>
			Ask for approval</button
		>
	{:else if view === 'finish' || view === 'uncertain'}
		<p>
			{view === 'uncertain'
				? 'Retry this same request. Don’t start a new World.'
				: 'Your backup is checked. Confirm when you’re ready to create the World.'}
		</p>
		<div class="actions">
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={busy}
				onclick={() => run(approve)}>Ask for approval again</button
			>
			{#if !approvalNeeded}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={busy}
					onclick={() => run(finish)}
				>
					{view === 'uncertain' ? 'Retry creation' : 'Finish creating World'}</button
				>
			{/if}
		</div>
	{:else if view === 'created'}
		<p>Open your World to set up character sheets, invite players and start a scene.</p>
		<button
			class="m-button m-button--variant_filled action"
			type="button"
			disabled={busy}
			onclick={() => run(enter)}>Open World</button
		>
	{:else if view === 'member' && panel === 'sheet' && memberPlay === 'available'}
		<button class="m-button m-button--variant_text action" type="button" onclick={backToWorld}>
			<span class="m-icon" aria-hidden="true">arrow_back</span>Back to World
		</button>
		{#await import('#lib/world-management/WorldManager.svelte')}
			<p role="status">Loading settings…</p>
		{:then Manager}
			<Manager.default bind:this={manager} initialSheet {actor} world={memberDid} />
		{:catch}
			<p role="alert">Couldn’t load the sheet editor. Return to the World and try again.</p>
		{/await}
	{:else if view === 'member' && panel === 'characters' && memberPlay === 'available' && player?.did === actor}
		{#await import('#lib/member-play/MemberCharacters.svelte')}
			<p role="status">Loading characters…</p>
		{:then Characters}
			<Characters.default bind:this={sheets} {player} world={memberDid} onback={backToWorld} />
		{:catch}
			<p role="alert">Couldn’t load characters.</p>
			<button class="m-button m-button--variant_text action" type="button" onclick={backToWorld}
				>Back to World</button
			>
		{/await}
	{:else if view === 'member' && panel}
		<p>Check member access again before continuing.</p>
		<button
			type="button"
			class="m-button m-button--variant_text action"
			onclick={() => hideMember()}>Back to setup</button
		>
	{:else if view === 'member'}
		<p>Member access confirmed.</p>
		<p>Who can read scenes: World members.</p>
		{#if memberPlay === 'available'}
			{#if !invitations}
				<div class="character-actions">
					<button
						class="m-button m-button--variant_outline"
						type="button"
						disabled={busy || scene?.isBusy()}
						onclick={() => openPanel('sheet')}
					>
						<span class="m-icon" aria-hidden="true">badge</span>Set up character sheet
					</button>
					{#if player?.did === actor}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							disabled={busy || scene?.isBusy()}
							onclick={() => openPanel('characters')}
						>
							<span class="m-icon" aria-hidden="true">person</span>Characters
						</button>
					{/if}
				</div>
			{/if}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				aria-expanded={invitations}
				onclick={() => (invitationActor = invitations ? '' : actor)}
			>
				{invitations ? 'Hide invitations' : 'Manage invitations'}
			</button>
			{#if invitations}
				<Membership world={memberDid} {actor} privatePortal />
			{/if}
			<MemberSceneOpen bind:this={scene} {actor} world={memberDid} onrecheck={() => run(enter)} />
			<a
				class="m-button m-button--variant_text action"
				href={resolve('/play/continue')}
				data-sveltekit-preload-data="false">Member scenes</a
			>
		{:else if memberPlay === 'unavailable'}
			<p>Scene access checks are unavailable. Try again later.</p>
		{/if}
	{:else if view === 'unsaved' || view === 'expired'}
		{#if view === 'unsaved'}
			<p>
				The information needed to continue was only in the original page. This draft did not finish
				creating a World.
			</p>
		{/if}
		<button
			class="m-button m-button--variant_text action"
			type="button"
			disabled={busy}
			onclick={() => run(discard)}
		>
			{view === 'unsaved' ? 'Discard draft and start again' : 'Start again'}</button
		>
	{:else if view === 'unavailable'}
		<p>Only the original sign-in can continue this setup. The World may already exist.</p>
		<p>
			You can set this request aside in this tab without cancelling it. Check your Worlds before
			starting another.
		</p>
		{#if memberPlay === 'available'}
			<a class="m-button m-button--variant_outline action" href={resolve('/play/continue')}
				>Return to member scenes</a
			>
		{/if}
		<button
			class="m-button m-button--variant_text action"
			type="button"
			disabled={busy}
			onclick={() => run(restore)}>Check again</button
		>
		<button
			class="m-button m-button--variant_text action"
			type="button"
			disabled={busy}
			onclick={setAside}>Set aside and return to setup</button
		>
	{/if}
	{#if message}<p role="alert">{message}</p>{/if}
	{#if view === 'created' || (view === 'member' && !panel)}
		<button
			class="m-button m-button--variant_text action"
			type="button"
			disabled={busy || scene?.isBusy()}
			onclick={() => {
				if (!scene || scene.canLeave()) leaveSetup();
			}}>Start another World</button
		>
	{:else if (view === 'prepare' && attempt) || view === 'details' || view === 'finish'}
		<button
			class="m-button m-button--variant_text action"
			type="button"
			disabled={busy}
			onclick={() => run(discard)}>Discard draft</button
		>
	{/if}
</section>

<style>
	.character-actions {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(224px, 100%), 1fr));
		gap: 8px;
	}
</style>
