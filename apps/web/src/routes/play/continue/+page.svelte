<script lang="ts">
	import { invalidateAll, replaceState } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { flushSync, onDestroy, onMount, tick, untrack } from 'svelte';
	import Campaign from '#lib/campaign/Campaign.svelte';
	import PlayerNotes from '#lib/notes/PlayerNotes.svelte';
	import GmDesk from '#lib/world-management/GmDesk.svelte';
	import SceneManagement from '#lib/member-play/SceneManagement.svelte';
	import { selectMemberActivity } from '#lib/activity/member.js';
	import Membership from '#lib/components/Membership.svelte';
	import WorldManager from '#lib/world-management/WorldManager.svelte';
	import MemberCharacters from '#lib/member-play/MemberCharacters.svelte';
	import MemberWorlds from '#lib/member-play/MemberWorlds.svelte';
	import MemberSceneOpen from '#lib/member-play/MemberSceneOpen.svelte';
	import { opening } from '#lib/member-play/attempt.js';
	import { reenterMembersWorld } from '#lib/world-creation/members-world-api.js';
	import { XrpcError } from '#lib/api.js';
	import {
		changeMemberChoice,
		openMemberScene,
		type HostedWorld,
		decodeMemberSceneStatus,
		followMemberConsent,
		isOpaqueMemberId,
		selectMemberRoster,
		startRosterConsent,
		directoryEntries,
		type DirectoryEntry,
		type MemberDirectory,
		type MemberSceneChoice,
		type MemberSceneOpening,
		type MemberSceneStatus,
		type Place
	} from '#lib/member-play/api.js';
	import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
	import MemberSceneThread from '#lib/member-play/MemberSceneThread.svelte';
	import MemberNav, { type Panel } from '#lib/member-play/MemberNav.svelte';
	import MemberTheme from '#lib/member-play/MemberTheme.svelte';
	import MemberOverview from '#lib/member-play/MemberOverview.svelte';
	import MemberLore from '#lib/member-play/MemberLore.svelte';
	import MemberTurn from '#lib/member-play/MemberTurn.svelte';
	import Away from '#lib/away/Away.svelte';
	import AllScenes from '#lib/member-play/AllScenes.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { consumeWorld, type ActivitySelection } from '#lib/member-play/handoff.js';
	import { reading, type Move } from '#lib/member-play/reading.svelte.js';
	import {
		hostedWorld,
		readOverview,
		resumeRoster,
		type Overview,
		type Target
	} from '#lib/member-play/table.js';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let choice = $state.raw<MemberSceneChoice | null>(null);
	let directory = $state<MemberDirectory | null>(null);
	let worldInput = $state('');
	let invitationActor = $state('');
	let membership = $state('');
	let roster = $state<Membership>();
	let membersOnly = $state<boolean>();
	let archived = $state(false);
	const privatePlay = $derived(data.memberPlayEnabled && data.memberPlay === 'available');
	let selectedWorld = $state.raw<HostedWorld>();

	type Opener = 'owner' | 'delegate';

	let setupFor = $state<Opener>();
	let manage = $state(false);
	let characters = $state.raw<{ actor: string; world: string }>();
	let sheets = $state<MemberCharacters>();
	let manager = $state<WorldManager>();
	let desk = $state<GmDesk>();
	let campaign = $state<Campaign>();
	let notes = $state<PlayerNotes>();
	let sceneEditor = $state<SceneManagement>();
	let editChoice = $state<string>();
	let sceneSetup = $state<MemberSceneOpen>();
	let openingAttempt = $state<string | null>(null);
	let opened = $state.raw<MemberSceneChoice>();
	let labels = $state.raw<DirectoryEntry[]>([]);
	let rosterApproval = $state('');
	let sceneApproval = $state(false);
	let composer = $state<MemberPostControls>();
	const reader = reading();
	const scene = $derived(reader.page);
	let panel = $state<Panel>('Overview');
	let table = $state.raw<Overview>();
	let scenesOnly = $state(false);
	let loading = $state.raw<AbortController>();
	let resumeAttempt = $state<string>();
	let waitingWorld: ReturnType<typeof consumeWorld>;
	let renew = $state(false);
	let resumeReader = false;
	let checkPending = $state(false);
	let pausedPanel = $state(false);
	let awayList = $state<Away>();
	let lore = $state<MemberLore>();
	let away = $state<Away>();
	let turn = $state<MemberTurn>();
	let allScenes = $state<AllScenes>();
	let turnArchived = $state(false);
	const worldArchived = $derived(scene?.archived || table?.archived || turnArchived);
	const readOnly = $derived(worldArchived || scene?.closed);

	const inWorld = $derived(
		!!table && table.actor === data.session?.did && table.world === worldInput
	);

	const postingChoice = $derived(
		scene && choice?.purpose === 'post' && choice.status === 'ready' ? choice : null
	);

	const canPreparePosting = $derived(
		data.postingAvailable &&
			scene &&
			(!readOnly || data.draftAvailable) &&
			choice?.purpose === 'read' &&
			choice.status === 'ready'
	);

	let pausedSelection = $state<string>();
	let busy = $state(false);

	const worldBusy = $derived(
		busy ||
			!!sceneSetup?.isBusy() ||
			!!manager?.isBusy() ||
			!!desk?.isBusy() ||
			!!campaign?.isBusy() ||
			!!notes?.isBusy() ||
			!!sceneEditor?.isBusy() ||
			!!sheets?.isBusy() ||
			!!composer?.isBusy() ||
			!!turn?.isBusy() ||
			!!allScenes?.isBusy() ||
			!!lore?.isBusy() ||
			!!away?.isBusy() ||
			!!awayList?.isBusy()
	);

	let issue = $state('');
	let hidden = $state(false);
	let keepDraft = $state(false);
	let showDraft = $state(false);
	let notice = $state('');
	let main = $state<HTMLElement | null>(null);
	let active = true;
	let sceneGeneration = 0;

	const directoryNote: Record<MemberDirectory, string> = {
		empty: 'No scenes yet.',
		sole: '',
		multiple: 'No unique directory labels. Ask the owner about sharing scenes.',
		incomplete: 'We couldn’t check the full scene directory.'
	};

	function forgetScene(): void {
		editChoice = undefined;
		pausedSelection = undefined;
		reader.clear();
		turnArchived = false;
		sceneApproval = false;
	}

	function canLeaveWorld(): boolean {
		return (
			!worldBusy &&
			!roster?.isBusy() &&
			(!sceneSetup || sceneSetup.canLeave()) &&
			(!manager || manager.canLeave()) &&
			(!desk || desk.canLeave()) &&
			(!campaign || campaign.canLeave()) &&
			(!notes || notes.canLeave()) &&
			(!sceneEditor || sceneEditor.canLeave()) &&
			(!sheets || sheets.canLeave()) &&
			(!lore || lore.canLeave()) &&
			(!away || away.canLeave())
		);
	}

	function forgetWorld(keepSheet = false): void {
		clearTable();
		resumeReader = false;
		pausedPanel = false;
		resumeAttempt = undefined;
		panel = 'Overview';
		forgetScene();
		worldInput = '';
		invitationActor = '';
		membership = '';
		archived = false;
		membersOnly = undefined;
		selectedWorld = undefined;

		if (!keepSheet) characters = undefined;
		manage = false;
		setupFor = undefined;
		labels = [];
		rosterApproval = '';
		directory = null;
	}

	// A layout refresh can supply a new object for the same session and choice.
	// Never reset an editor just because another part of the page refreshed.
	const account = $derived(data.session?.did);
	let writer = $state<string>();

	const quoteTarget = $derived(
		postingChoice &&
			privatePlay &&
			data.postingAvailable &&
			writer === account &&
			!hidden &&
			!readOnly &&
			!loading &&
			(!data.tableAvailable || inWorld || scenesOnly) &&
			!worldBusy &&
			!roster?.isBusy() &&
			composer?.canQuote()
			? { account, scene, postingChoice, composer }
			: undefined
	);

	const onquote = $derived.by(() => {
		const target = quoteTarget;

		if (!target) return;

		// A previous page's button must never write to a replacement editor.
		return (text: string) => {
			if (active && !document.hidden && quoteTarget === target) target.composer.quote(text);
		};
	});

	$effect(() => {
		const did = account;
		const pending = did && privatePlay ? data.pending : null;

		untrack(() => {
			if (hidden) {
				if (writer !== did) forgetWorld();

				return;
			}

			if (writer === did && privatePlay && (worldInput || choice || checkPending)) return;

			installStatus(did, pending);
		});
	});

	function installStatus(did: string | undefined, pending: MemberSceneChoice | null) {
		writer = did;
		sceneGeneration++;
		forgetWorld();
		checkPending = false;
		openingAttempt = did ? opening.read(did) : null;
		choice = pending;
		waitingWorld = undefined;

		if (choice) panel = 'Play';
	}

	async function checkRequest() {
		const did = account;
		const generation = sceneGeneration;

		await invalidateAll();

		if (!active || document.hidden || !did || did !== account || generation !== sceneGeneration)
			return;

		if (!privatePlay) {
			issue = 'Couldn’t check your request. Try again.';

			return;
		}

		const target = waitingWorld;
		installStatus(did, data.pending);

		if (target) await fromHome(target.world, target.scene);
		else if (!choice) notice = 'No scene request is waiting.';
		focusHeading();
	}

	onMount(() => {
		const arriving = consumeWorld(data.session?.did ?? '');
		const url = new URL(location.href);
		const outcome = url.searchParams.get('consent');

		if (url.searchParams.has('consent') || url.searchParams.has('consentAttempt')) {
			replaceState(resolve('/play/continue'), {});

			if (outcome === 'denied' || outcome === 'retry') notice = 'Approval didn’t complete.';
			else if (outcome === 'granted' && !data.pending) {
				const attempt = url.searchParams.get('consentAttempt');

				if (data.tableAvailable && attempt && isOpaqueMemberId(attempt)) resumeAttempt = attempt;
				else notice = 'Approval received. Choose your World again.';
			}
		}

		if (arriving && !outcome && privatePlay) {
			if (writer !== data.session?.did) installStatus(data.session?.did, data.pending);
			void run(() => fromHome(arriving.world, arriving.scene));
		}

		const controller = new AbortController();
		const { signal } = controller;
		window.addEventListener('motet:changing-account', () => hidePrivateView(true), { signal });
		window.addEventListener('motet:stale-account', () => hidePrivateView(true), { signal });
		window.addEventListener(
			'motet:account-check-failed',
			() => {
				if ((active && panel === 'Play' && choice?.status === 'ready') || composer?.recovering())
					pauseReading();
			},
			{ signal }
		);
		window.addEventListener('motet:leaving-account', () => hidePrivateView(), { signal });

		return () => controller.abort();
	});

	onDestroy(() => {
		active = false;
		loading?.abort();
		reader.clear();
	});

	// Another tab can change the account without asking about this draft. Keep the text out
	// of sight until the account guard confirms the same writer and they ask for it.
	function hidePrivateView(keep = false): void {
		active = false;
		sceneGeneration++;
		flushSync(() => {
			if (keep) composer?.recoverText();
			waitingWorld = undefined;
			keepDraft = keep && !!composer;
			showDraft = false;
			hidden = true;
			busy = false;
			issue = '';
			notice = '';

			if (keep && (lore || away || manager || desk || campaign)) {
				checkPending ||= !!choice;
				pausePanel();
			} else forgetWorld(keep && sheets?.suspend());

			choice = null;
		});
	}

	function focusHeading(): void {
		void tick().then(() => {
			if (!main || document.hidden) return;
			const target = main.querySelector<HTMLElement>('[data-member-heading]');
			(target ?? main).focus();
		});
	}

	async function run(action: () => Promise<void>): Promise<void> {
		if (busy || !active || document.hidden) return;

		const generation = sceneGeneration;
		busy = true;
		issue = '';
		notice = '';

		try {
			await action();
		} catch (error) {
			if (!active || generation !== sceneGeneration) return;

			if (error instanceof XrpcError && (error.status === 401 || error.error === 'AuthRequired'))
				window.dispatchEvent(new Event('motet:stale-account'));
			else issue = 'We couldn’t complete that step. Try again.';
		} finally {
			if (active) busy = false;
		}
	}

	function clearTable() {
		loading?.abort();
		loading = undefined;
		table = undefined;
		scenesOnly = false;
		renew = false;
	}

	// These components own the only in-tab copies. Never restore an editor
	// from the roster or a cookie alone. Each needs its own fresh grant.
	function pausePanel() {
		clearTable();
		forgetScene();
		pausedPanel = true;
		selectedWorld = undefined;
		lore?.suspend();
		away?.conceal();
		awayList?.conceal();
		manager?.pause();
		desk?.pause();
		campaign?.pause();
		sheets?.suspend();
		sceneSetup?.suspend();
	}

	function recoverDraft() {
		composer?.recoverText();
		showDraft = !document.hidden;
	}

	function denied() {
		if (!active) return;
		sceneGeneration++;
		checkPending ||= !!choice;
		recoverDraft();
		choice = null;

		if (lore || away || manager || desk || campaign || sheets || sceneSetup || notes) pausePanel();
		else forgetWorld();

		issue = 'World access could not be confirmed. Check your account and membership.';
		focusHeading();
	}

	// A selector from Home, a roster reply or a scene is never a membership grant.
	async function showTable(target: Target) {
		const actor = data.session?.did;

		const restoring = hidden && pausedPanel && actor === writer && target.world === worldInput;

		if (!actor || !privatePlay || (!active && !restoring) || document.hidden) return;

		if (!data.tableAvailable) {
			// Older hosts have no member overview. The owner editor checks its own grant.
			if (restoring && manager) {
				hidden = false;
				active = true;
				pausedPanel = false;
				manager.resume();
			}

			return;
		}

		loading?.abort();
		const request = new AbortController();
		loading = request;

		// Enabling posting replaces the read choice while its overview may still be in flight.
		const current = () =>
			!request.signal.aborted &&
			(target.id === undefined || target.id === choice?.id) &&
			(active || restoring) &&
			!document.hidden &&
			actor === data.session?.did;

		try {
			const fresh = await readOverview(actor, target, request.signal);

			if (!current()) return;

			if (restoring) {
				hidden = false;
				active = true;
			}

			if ((worldInput && worldInput !== fresh.world) || (manage && !fresh.owner)) {
				denied();

				return;
			}

			if (setupFor && (fresh.archived || sceneRole(fresh) !== setupFor)) sceneSetup?.suspend();

			if (pausedPanel) {
				pausedPanel = false;
				issue = '';
				lore?.resume();
				away?.resume();
				awayList?.resume();
				manager?.resume();
				desk?.resume();
				campaign?.resume();
			}

			scenesOnly = false;
			table = fresh;

			if (target.id && scene && panel === 'Play') {
				if (sceneRole(fresh)) {
					editChoice = target.id;
					sceneEditor?.resume();
				} else editChoice = undefined;
			}

			if (panel === 'GM desk' && !fresh.duties?.length) {
				panel = 'Overview';
				issue = 'Your GM duties have changed.';
			}

			worldInput = fresh.world;
			membership = fresh.owner ? 'owner' : 'member';
			membersOnly = true;
			archived = fresh.archived;
			renew = false;

			return fresh;
		} catch (error) {
			if (!current()) return;
			table = undefined;
			// Some older Worlds have public profiles and members-only scenes, but no private overview.
			scenesOnly =
				!pausedPanel &&
				(panel === 'Overview' || panel === 'Play') &&
				error instanceof XrpcError &&
				error.status === 501 &&
				error.error === 'NotSupported';

			if (scenesOnly) {
				selectedWorld = undefined;
				renew = false;
			} else if (
				error instanceof XrpcError &&
				(error.status === 401 || error.error === 'AuthRequired')
			)
				window.dispatchEvent(new Event('motet:stale-account'));
			else if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') renew = true;
			else if (restoring)
				issue = 'Couldn’t confirm World access. Check your account and try again.';
			else if (error instanceof XrpcError && [403, 404].includes(error.status)) denied();
			else issue = 'Couldn’t load World details. Check access again.';
		} finally {
			if (loading === request) loading = undefined;
		}
	}

	function changePanel(next: Panel) {
		if (!table || !active || document.hidden || !data.session || !canLeaveWorld()) return;

		if (next === panel && (next !== 'Play' || choice || directory !== null)) return;

		if (composer && !composer.canLeaveNotes()) return;

		if (next === 'Manage World' && !table.owner) return;

		if (next === 'GM desk' && !table.duties?.length) return;
		const did = table.world;
		issue = '';
		notice = '';
		setupFor = undefined;
		characters = undefined;
		manage = false;
		const reopen = !!pausedSelection || resumeReader;

		if (scene) {
			resumeReader = true;
			pauseScene();
		}

		panel = next;

		if (next === 'Play') {
			invitationActor = '';
			const pending = choice;

			if (pending) {
				if (pending.status === 'ready' && reopen) void run(() => viewScene(pending));
				else focusHeading();
			} else void run(() => checkWorld(did));

			return;
		}

		// Only a deliberate trip to Play may reserve the sole scene.
		directory = null;
		labels = [];
		invitationActor = data.session.did;

		if (next === 'Characters') characters = { actor: invitationActor, world: did };

		if (next === 'Manage World') manage = true;
		focusHeading();
	}

	function returnToWorld() {
		if (table) changePanel('Overview');
		else if (pausedPanel) goBack();
		else {
			if (!canLeaveWorld()) return;
			setMembership('');
			manage = false;
			characters = undefined;
			panel = 'Overview';
			focusHeading();
		}
	}

	function goBack() {
		if (!canLeaveWorld() || (composer && !composer.canLeave())) return;

		if (choice) {
			panel = 'Play';
			characters = undefined;
			manage = false;
			setupFor = undefined;
			forgetScene();
			clearTable();
		} else forgetWorld();
		focusHeading();
	}

	async function fromHome(did: string, selection?: ActivitySelection) {
		if (!data.session || !active || !hostedWorld(did)) return;

		if (choice) {
			waitingWorld = { world: did, scene: selection };
			notice = 'Finish or cancel your current scene request before continuing.';

			return;
		}

		if (selection) return fromActivity(did, selection);

		worldInput = did;
		invitationActor = data.session.did;
		panel = 'Overview';
		focusHeading();
	}

	// Activity is a hint, not a read grant. Recheck the page before asking for consent.
	async function fromActivity(world: string, selection: ActivitySelection) {
		const did = data.session?.did;

		if (!did || choice) return;
		const generation = sceneGeneration;
		const request = new AbortController();
		loading = request;

		const current = () =>
			active &&
			!document.hidden &&
			!request.signal.aborted &&
			account === did &&
			generation === sceneGeneration &&
			!choice;

		try {
			const pending = await selectMemberActivity(did, world, selection, request.signal);

			if (!current()) return;
			panel = 'Play';
			chooseDirectoryEntry(pending);
			sceneApproval = true;
		} catch (error) {
			if (current()) directoryError(world, error instanceof XrpcError ? error : null);
		} finally {
			if (loading === request) loading = undefined;
		}
	}

	async function returnToScenes() {
		const actor = data.session?.did;

		if (!actor || !resumeAttempt || choice) return;
		const attempt = resumeAttempt;
		const current = sceneGeneration;

		try {
			const did = await resumeRoster(actor, attempt);

			if (!active || data.session?.did !== actor || current !== sceneGeneration || document.hidden)
				return;
			resumeAttempt = undefined;
			await checkWorld(did);
		} catch {
			if (active && current === sceneGeneration)
				issue = 'Couldn’t resume that request. Choose your World below.';
		}
	}

	function chooseDirectoryEntry(selected: MemberSceneChoice) {
		if (!active || document.hidden || choice) return;
		checkPending = false;
		labels = [];
		choice = selected;
		focusHeading();
	}

	function directoryError(did: string, fault: XrpcError | null) {
		if (!active || document.hidden) return;

		if (fault?.status === 401 || fault?.error === 'AuthRequired') {
			window.dispatchEvent(new Event('motet:stale-account'));

			return;
		}

		forgetWorld();
		checkPending = false;

		if (fault?.status === 403 && fault.error === 'ConsentRequired') rosterApproval = did;
		else if (fault?.status === 409 && fault.error === 'ContinuationInUse') {
			checkPending = true;
			issue = 'Finish or cancel your other member access request before trying again.';
		} else if (fault && fault.status >= 400 && fault.status < 500) {
			issue = 'This directory is no longer available. Check member access again.';
		} else {
			checkPending = true;
			issue = 'We couldn’t confirm your scene request. Check whether it went through.';
		}

		focusHeading();
	}

	function visibilityChanged() {
		if (!active) {
			if (document.hidden) {
				flushSync(() => {
					clearTable();
					showDraft = false;
				});
			}

			return;
		}

		if (!document.hidden) {
			// Membership refreshes its own roster. A directory lookup, by
			// contrast, can select a scene, so wait for an explicit action.
			if (
				worldInput &&
				membership &&
				membersOnly &&
				(panel !== 'Overview' || setupFor) &&
				(!choice || panel !== 'Play') &&
				!pausedPanel
			)
				void showTable({ world: worldInput });

			return;
		}

		pauseReading();
	}

	function pauseReading() {
		sceneGeneration++;
		flushSync(() => {
			clearTable();
			showDraft = false;
			selectedWorld = undefined;
			waitingWorld = undefined;
			checkPending ||= !choice && (!!allScenes?.isBusy() || busy);
			labels = [];
			directory = null;

			if (choice?.status === 'ready') pauseScene();
		});
	}

	function selectWorld(item: HostedWorld): void {
		if (busy || !data.session || !active) return;
		issue = '';
		notice = '';
		resumeAttempt = undefined;
		worldInput = item.did;
		selectedWorld = item;
		invitationActor = data.session.did;
		focusHeading();
	}

	function setMembership(status: string, policy?: boolean, readOnly = false): void {
		archived = readOnly;
		membership = status;
		// Older tenors only report policy in the directory. A DID alone tells us nothing.
		membersOnly =
			status === 'owner' || status === 'member' || status === 'invited'
				? (policy ?? selectedWorld?.membersOnly)
				: undefined;

		if (!membersOnly || (status !== 'owner' && status !== 'member')) setupFor = undefined;

		if (status === 'outside') {
			const pending = choice;

			if (pending) {
				recoverDraft();
				checkPending = true;
			}

			choice = null;
			forgetWorld();
			notice = 'You’re not a member of this World.';
		} else if (membersOnly && (status === 'owner' || status === 'member')) {
			void showTable({ world: worldInput });
		} else clearTable();
	}

	// The overview tells us which actions to offer, not whether the host will allow them.
	function sceneRole(info: Overview): Opener | undefined {
		if (info.owner) return 'owner';

		if (info.duties?.includes('scenes')) return 'delegate';
	}

	const openingRole = $derived.by((): Opener | undefined => {
		if (choice || !privatePlay || !membersOnly || archived || loading) return;

		if (data.tableAvailable) return inWorld && table ? sceneRole(table) : undefined;

		if (membership === 'owner') return 'owner';
	});

	async function checkSceneDuty() {
		const fresh = await showTable({ world: worldInput });

		return !!fresh && openingRole === 'delegate';
	}

	async function checkOpeningAccess(): Promise<void> {
		const did = worldInput;
		const generation = sceneGeneration;
		const actor = data.session?.did;
		const role = openingRole;

		if (!actor || !role || roster?.isBusy() || (setupFor && setupFor !== role)) return;

		const current = () =>
			active &&
			actor === data.session?.did &&
			generation === sceneGeneration &&
			!document.hidden &&
			worldInput === did &&
			openingRole === role;

		try {
			const result = await reenterMembersWorld(did, 'play');

			if (!current() || followMemberConsent(result.authorizeUrl)) return;

			if (result.did !== did || result.access !== 'member' || result.sceneRead !== 'membersOnly')
				throw new Error('Unconfirmed World');
			setupFor = role;
		} catch (error) {
			if (!current()) return;

			if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') renew = true;
			else if (error instanceof XrpcError && [403, 404].includes(error.status)) {
				if (data.tableAvailable || setupFor) pausePanel();
				else forgetWorld();
				issue = 'Couldn’t confirm permission to open scenes. Check your World access.';
			} else throw error;
		}
	}

	function clearOpening(actor: string, attempt: string) {
		if (opening.read(actor) === attempt) opening.write(actor, null);
		openingAttempt = null;
		opened = undefined;
	}

	async function retryOpening(selected: MemberSceneChoice): Promise<void> {
		const actor = data.session?.did;
		const attempt = openingAttempt;

		if (!actor || !attempt || choice !== selected || selected.status !== 'opening') return;
		let result: MemberSceneOpening;

		try {
			// The tab hint may predate the current opening in another tab.
			result = await openMemberScene(actor, attempt, selected.id);
		} catch (error) {
			if (!(error instanceof XrpcError && error.status === 404 && error.error === 'NotFound'))
				throw error;

			if (!active || choice !== selected || actor !== data.session?.did) return;
			clearOpening(actor, attempt);
			choice = null;
			forgetWorld();
			issue = 'This request changed or expired. Check your scenes before opening another.';
			focusHeading();

			return;
		}

		if (!active || choice !== selected || actor !== data.session?.did) return;

		if (result.opened !== true) throw new Error('Unconfirmed opening');

		// The scene can open even if the request expired before it could be selected.
		opened = selected;
		const next = decodeMemberSceneStatus({ pending: result.pending ?? null })?.pending;

		if (
			result.continuation !== 'selected' ||
			next?.id !== selected.id ||
			next.purpose !== 'read' ||
			next.status !== 'selected'
		)
			return;

		clearOpening(actor, attempt);
		choice = next;
		focusHeading();
	}

	async function enterWorld(findScenes: boolean): Promise<void> {
		const did = worldInput.trim();

		if (!hostedWorld(did)) {
			issue = 'Enter the World DID you were given.';

			return;
		}

		if (!findScenes || !privatePlay) {
			worldInput = did;
			invitationActor = data.session?.did ?? '';
			focusHeading();

			return;
		}

		await checkWorld(did);
	}

	async function checkWorld(did: string, labelChoice?: string): Promise<void> {
		const actor = data.session?.did;

		if (!actor || choice || document.hidden) return;
		const generation = sceneGeneration;

		const current = () =>
			active &&
			generation === sceneGeneration &&
			privatePlay &&
			actor === data.session?.did &&
			!document.hidden;

		forgetWorld();

		try {
			const result = await selectMemberRoster(did, labelChoice);

			if (!current()) return;
			checkPending = false;
			const pending = decodeMemberSceneStatus({ pending: result.pending ?? null })?.pending;

			if (
				!Object.hasOwn(directoryNote, result.directory) ||
				(labelChoice !== undefined && result.directory !== 'sole') ||
				(result.directory === 'sole') !== !!pending
			)
				throw new Error('Unconfirmed directory');

			if (result.directory === 'multiple' && result.choices?.length)
				labels = directoryEntries(result.choices);
			worldInput = did;
			directory = result.directory;
			panel = 'Play';

			if (pending) choice = pending;

			if (data.tableAvailable) void showTable({ world: did });
			focusHeading();
		} catch (error) {
			if (!current()) return;
			directoryError(did, error instanceof XrpcError ? error : null);
		}
	}

	async function approveRoster(did: string): Promise<void> {
		const reply = await startRosterConsent(did);

		if (
			!active ||
			document.hidden ||
			rosterApproval !== did ||
			followMemberConsent(reply.authorizeUrl)
		)
			return;
		await checkWorld(did);
	}

	async function approveScene(selected: MemberSceneChoice): Promise<void> {
		const actor = account;

		if (!actor || writer !== actor || choice !== selected) return;
		const generation = sceneGeneration;

		const current = () =>
			active &&
			generation === sceneGeneration &&
			actor === account &&
			choice === selected &&
			!document.hidden;

		try {
			const reply = await changeMemberChoice('consent', selected, actor);

			if (!current()) return;
			const pending = decodeMemberSceneStatus(reply)?.pending;

			if (
				pending?.id !== selected.id ||
				pending.purpose !== selected.purpose ||
				pending.status !== (reply.authorizeUrl === undefined ? 'ready' : 'authorizing')
			)
				throw new Error('Unconfirmed approval');

			if (followMemberConsent(reply.authorizeUrl)) return;
			choice = pending;
			sceneApproval = false;
		} catch (error) {
			if (!current()) return;

			if (error instanceof XrpcError && expireScene(selected.id, error.error, error.status)) return;

			// The server may have advanced the request even if we lost its reply.
			choice = null;
			forgetWorld();
			checkPending = true;
			issue = 'Couldn’t confirm approval. Check your pending request.';
		}

		focusHeading();
	}

	async function preparePosting(selected: MemberSceneChoice): Promise<void> {
		const actor = account;

		if (
			!actor ||
			writer !== actor ||
			!canPreparePosting ||
			choice !== selected ||
			(sceneEditor && !sceneEditor.canLeave())
		)
			return;
		let reply: MemberSceneStatus;

		try {
			reply = await changeMemberChoice('preparePost', selected, actor);
		} catch (error) {
			if (!active || choice !== selected) return;

			if (error instanceof XrpcError && expireScene(selected.id, error.error, error.status)) return;
			throw error;
		}

		if (!active || choice !== selected) return;

		const pending = decodeMemberSceneStatus(reply)?.pending;

		if (
			!pending ||
			pending.purpose !== 'post' ||
			pending.status !== 'selected' ||
			pending.id === selected.id
		)
			throw new Error('Unconfirmed posting choice');

		forgetScene();
		choice = pending;
		sceneApproval = true;
		focusHeading();
	}

	async function cancelChoice(selected: MemberSceneChoice): Promise<void> {
		if (
			choice !== selected ||
			(sceneEditor && !sceneEditor.canLeave()) ||
			(composer && !composer.canLeave())
		)
			return;
		const actor = data.session?.did;
		const attempt = openingAttempt;

		if (!actor || writer !== actor) return;

		try {
			const reply = await changeMemberChoice('cancel', selected, actor);

			if (reply.pending !== null) throw new Error('Unconfirmed cancellation');
		} catch (error) {
			if (!(error instanceof XrpcError && error.status === 404 && error.error === 'NotFound'))
				throw error;

			if (!active || choice !== selected) return;

			if (selected.status === 'opening') {
				issue = 'This request changed or expired. Check its status.';

				return;
			}

			issue = 'This request is no longer available. Check member access again.';
		}

		if (!active || choice !== selected || actor !== data.session?.did) return;
		checkPending = false;

		if (selected.status === 'opening' && actor && attempt) clearOpening(actor, attempt);
		choice = null;
		forgetWorld();

		if (waitingWorld) {
			const target = waitingWorld;
			waitingWorld = undefined;
			await fromHome(target.world, target.scene);
		}

		focusHeading();
	}

	function expireScene(id: string, code: string, status = 0): boolean {
		if (!active || choice?.id !== id) return false;

		if (code === 'AuthRequired' || status === 401) {
			window.dispatchEvent(new Event('motet:stale-account'));

			return true;
		}

		if (
			![403, 404].includes(status) &&
			!['NotFound', 'Forbidden', 'ConsentRequired', 'NotSupported'].includes(code)
		)
			return false;

		if (choice.purpose === 'post') recoverDraft();
		checkPending = true;
		choice = null;
		forgetWorld();

		if (!composer?.recovering())
			issue = 'Scene access could not be confirmed. Check member access again.';
		focusHeading();

		return true;
	}

	function pauseScene() {
		// A tab hide must conceal, not unmount, an unfinished cast change.
		const editing = editChoice;
		sceneEditor?.suspend();
		forgetScene();
		editChoice = editing;

		if (choice?.purpose === 'post') pausedSelection = choice.id;
	}

	async function mark(selected: MemberSceneChoice, place: Place) {
		const actor = data.session?.did;

		if (!actor || !data.progressAvailable || selected !== choice || !scene || document.hidden)
			return;

		try {
			await reader.update(actor, selected.id, place);
		} catch (error) {
			if (active && selected === choice && error instanceof XrpcError)
				expireScene(selected.id, error.error, error.status);
		}
	}

	async function viewScene(
		selected: MemberSceneChoice,
		move: Move = { kind: 'first' }
	): Promise<void> {
		if (selected.status === 'selected') {
			sceneApproval = true;
			focusHeading();

			return;
		}

		const actor = data.session?.did;

		if (!actor || selected.status !== 'ready') return;
		const generation = sceneGeneration;

		const current = () =>
			active &&
			privatePlay &&
			!document.hidden &&
			choice === selected &&
			generation === sceneGeneration &&
			actor === writer &&
			actor === account &&
			(move.kind !== 'saved' || data.progressAvailable === true);

		if (!current()) return;

		try {
			const loaded = await reader.load(actor, selected, move, {
				track: data.progressAvailable === true,
				current
			});

			if (!current() || !loaded) return;
			pausedSelection = undefined;
			resumeReader = false;
			turnArchived = false;
			panel = 'Play';

			if (data.tableAvailable) void showTable({ id: selected.id });
			focusHeading();
		} catch (error) {
			if (!current()) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && expireScene(selected.id, error.error, error.status)) return;
			pauseScene();

			if (move.kind === 'published')
				issue = 'Your post was published. We couldn’t refresh the scene.';
			else if (code === 'ContinuationInUse')
				issue = 'Another member access request is in progress.';
			else if (move.kind === 'saved')
				issue = 'Couldn’t continue. Try again or choose View scene to start at the first page.';
			else issue = 'We couldn’t load the scene. Try again later.';
			focusHeading();
		}
	}
</script>

<svelte:head><title>Member access · Motet</title></svelte:head>
<svelte:document onvisibilitychange={visibilityChanged} />
<svelte:window
	onpagehide={() => hidePrivateView()}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

{#snippet continueReading(selected: MemberSceneChoice)}
	<button
		class="m-button m-button--variant_outline"
		type="button"
		disabled={worldBusy || !!roster?.isBusy()}
		onclick={() => run(() => viewScene(selected, { kind: 'saved' }))}
		>Continue from saved place</button
	>
{/snippet}

<MemberTheme details={inWorld ? table?.details : undefined}>
	<main
		class="m-world__page member-page"
		id="main-content"
		tabindex="-1"
		bind:this={main}
		aria-busy={worldBusy}
		class:table-page={inWorld}
	>
		{#if !hidden && inWorld && table}
			<MemberNav
				world={table.world}
				name={table.details.displayName}
				handle={selectedWorld && worldHandle(selectedWorld)}
				active={panel}
				owner={table.owner}
				gm={!!table.duties?.length}
				archived={table.archived}
				disabled={worldBusy || !!roster?.isBusy()}
				onchange={changePanel}
				onleave={goBack}
			/>
		{/if}
		{#if hidden}
			<h1 class="m-world__sceneTitle">Member access</h1>
			{#if pausedPanel}
				<p>Sign back in to the same account to continue editing in this tab.</p>
				<button
					type="button"
					class="m-button m-button--variant_filled"
					disabled={!!loading || account !== writer}
					onclick={() => showTable({ world: worldInput })}>Check World access</button
				>
			{:else}
				<p role="alert">Reload to check your account.</p>
			{/if}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		{/if}
		{#if panel === 'Campaign' && data.session && invitationActor === account && worldInput}
			{#key `${data.session.did}/${worldInput}`}
				<Campaign
					bind:this={campaign}
					actor={data.session.did}
					world={worldInput}
					membersOnly
					onDenied={denied}
				/>
			{/key}
		{:else if panel === 'GM desk' && data.session && invitationActor === account && worldInput}
			{#key `${data.session.did}/${worldInput}`}
				<GmDesk
					bind:this={desk}
					actor={data.session.did}
					world={worldInput}
					membersOnly
					openScenes={() => changePanel('Play')}
					openLore={() => changePanel('Lore')}
					onDenied={denied}
				/>
			{/key}
		{:else if panel === 'Lore' && data.session && invitationActor === account && worldInput}
			{#if !hidden}<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>Lore</h1>{/if}
			{#key `${data.session.did}/${worldInput}`}
				<MemberLore
					bind:this={lore}
					actor={data.session.did}
					world={worldInput}
					{archived}
					onDenied={denied}
				/>
			{/key}
		{:else if panel === 'Away' && data.session && invitationActor === account && worldInput}
			{#if !hidden}<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>Away</h1>{/if}
			{#key `${data.session.did}/${worldInput}`}
				<Away
					bind:this={away}
					actor={data.session.did}
					world={worldInput}
					{archived}
					membersOnly
					onDenied={denied}
				/>
				<Away
					bind:this={awayList}
					list
					actor={data.session.did}
					world={worldInput}
					{archived}
					membersOnly
					onDenied={denied}
				/>
			{/key}
		{:else if manage && data.session && invitationActor === data.session.did && membership === 'owner' && membersOnly && privatePlay}
			{#if !hidden}<header class="m-world__sceneHeader">
					<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>Manage World</h1>
				</header>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={returnToWorld}
					disabled={worldBusy}
				>
					<span class="m-icon" aria-hidden="true">arrow_back</span> Back to World
				</button>{/if}
			<div class="private-manager">
				{#key `${data.session.did}/${worldInput}`}
					<WorldManager
						bind:this={manager}
						world={worldInput}
						actor={data.session.did}
						membersOnly
						onDenied={denied}
						openScenes={() => changePanel('Play')}
						openLore={() => changePanel('Lore')}
						onSaved={() => showTable({ world: worldInput })}
					/>
				{/key}
			</div>
		{:else if hidden}
			<!-- No other private view can outlive the account guard. -->
		{:else if scene && choice && data.session}
			{@const selected = choice}
			{@const locked = worldBusy || !!roster?.isBusy()}
			{#if data.tableAvailable && !scenesOnly && !scene.closed}
				{#key scene}
					<MemberTurn
						bind:this={turn}
						actor={data.session.did}
						id={selected.id}
						archived={!!readOnly}
						disabled={busy || !!composer?.isBusy() || !!sceneEditor?.isBusy()}
						onArchive={() => (turnArchived = true)}
						onDenied={() => expireScene(selected.id, 'Forbidden')}
					/>
				{/key}
			{/if}
			{#if reader.warning}<p role="alert">{reader.warning}</p>{/if}
			{#if data.progressAvailable && reader.beyondPage}
				{@render continueReading(selected)}
			{/if}
			<MemberSceneThread
				actor={data.session.did}
				selection={selected.id}
				{scene}
				laterPage={reader.later}
				busy={locked}
				bookmark={reader.bookmark}
				{onquote}
				onback={() => {
					if ((sceneEditor && !sceneEditor.canLeave()) || (composer && !composer.canLeave()))
						return;
					forgetScene();
					focusHeading();
				}}
				onpage={(after) =>
					run(() => viewScene(selected, after ? { kind: 'next', after } : { kind: 'first' }))}
				onprevious={reader.previous
					? () => run(() => viewScene(selected, { kind: 'previous' }))
					: undefined}
				onrefresh={() => run(() => viewScene(selected, { kind: 'refresh' }))}
				onmark={data.progressAvailable ? (place) => run(() => mark(selected, place)) : undefined}
			/>
			{#if canPreparePosting}
				{#if readOnly}<p class="m-field__help">
						To copy or delete a saved draft, approve reading and posting for this scene. {scene.closed
							? 'This scene is closed.'
							: 'You can’t post while the World is archived.'}
					</p>{/if}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => run(() => preparePosting(selected))}
					disabled={locked}>{readOnly ? 'Access saved draft' : 'Enable posting'}</button
				>
			{/if}
		{:else}
			{#if !inWorld || panel !== 'Overview'}
				<header class="m-world__sceneHeader">
					<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>
						{panel === 'Characters'
							? panel
							: panel === 'Play' && (directory !== null || inWorld)
								? 'World scenes'
								: selectedWorld
									? worldLabel(selectedWorld)
									: 'Member access'}
					</h1>
				</header>
			{/if}
			{#if data.sessionUnavailable}
				<p>We couldn’t check your sign-in. Try again later.</p>
			{:else if !data.session}
				<p>Sign in to check member access.</p>
				<a
					class="m-button m-button--variant_filled"
					href={resolve('/sign-in?returnTo=%2Fplay%2Fcontinue')}>Sign in</a
				>
			{:else if !data.memberPlayEnabled}
				<p>Member access isn’t available here.</p>
			{:else if composer?.recovering()}
				<p role="alert">Scene access could not be confirmed.</p>
			{:else if choice && panel === 'Play'}
				{@const selected = choice}
				{#if directory !== null}<p>Member access confirmed.</p>{/if}
				{#if sceneApproval && selected.status === 'selected'}
					<p>
						{selected.purpose === 'post'
							? 'Allow Motet to read and post to this scene with your account provider.'
							: 'Allow Motet to read this scene with your account provider.'}
					</p>
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={() => run(() => approveScene(selected))}
						disabled={busy}
						>{selected.purpose === 'post'
							? 'Allow reading and posting'
							: 'Allow scene reading'}</button
					>
				{:else if selected.status === 'selected' || selected.status === 'ready'}
					{@const canContinue = selected.status === 'ready' && data.progressAvailable}
					{#if canContinue}
						<p class="m-field__help">Start on the first page or continue after your last mark.</p>
					{/if}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={() => run(() => viewScene(selected))}
						disabled={busy}>View scene</button
					>
					{#if canContinue}{@render continueReading(selected)}{/if}
				{:else if selected.status === 'authorizing'}
					<p>Approval is still pending.</p>
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => run(checkRequest)}
						disabled={busy}>Check approval</button
					>
				{:else if selected.status === 'opening'}
					<p>
						{opened === selected
							? 'Scene opened. We couldn’t get it ready to view.'
							: 'Scene opening hasn’t been confirmed.'}
					</p>
					{#if openingAttempt}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							disabled={busy}
							onclick={() => run(() => retryOpening(selected))}>Retry the same opening</button
						>
					{:else}
						<p>Check the request in the tab where you started it.</p>
					{/if}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => run(checkRequest)}
						disabled={busy}>Check status</button
					>
					<p class="m-field__help">Cancelling this request won’t undo a scene opening.</p>
				{:else}
					<p>Approval didn’t complete.</p>
				{/if}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => run(() => cancelChoice(selected))}
					disabled={busy}>Cancel request</button
				>
			{:else if directory !== null && panel === 'Play'}
				<p>Member access confirmed.</p>
				{#if labels.length}
					<section class="scene-directory" aria-labelledby="shared-scenes">
						<h2 id="shared-scenes">Shared scenes</h2>
						<p class="m-field__help">Only scenes with distinct directory labels are listed.</p>
						{#each labels as entry (entry.choice)}
							<button
								class="m-button m-button--variant_outline"
								type="button"
								disabled={worldBusy}
								onclick={() => run(() => checkWorld(worldInput, entry.choice))}
								>{entry.label}</button
							>
						{/each}
					</section>
				{:else if directoryNote[directory] && (directory === 'empty' || !data.tableAvailable)}<p>
						{directoryNote[directory]}
					</p>{/if}
				{#if data.tableAvailable && directory !== 'empty'}
					<AllScenes
						bind:this={allScenes}
						actor={data.session.did}
						world={worldInput}
						disabled={busy}
						onselect={chooseDirectoryEntry}
						onfailure={directoryError}
					/>
				{/if}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						forgetWorld();
						focusHeading();
					}}
					disabled={worldBusy}>Open a different World</button
				>
			{:else if panel === 'Play' && !choice && worldInput && membersOnly && data.tableAvailable}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={worldBusy}
					onclick={() => run(() => checkWorld(worldInput))}>Find scenes</button
				>
			{:else if rosterApproval}
				{@const selected = rosterApproval}
				<p>Ask your account provider to let Motet check member access for this World.</p>
				<button
					class="m-button m-button--variant_filled"
					type="button"
					onclick={() => run(() => approveRoster(selected))}
					disabled={busy}>Allow member access check</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						forgetWorld();
						focusHeading();
					}}
					disabled={busy}>Cancel request</button
				>
			{:else if characters}
				<!-- Keep a paused editor mounted outside the World navigation. -->
			{:else if invitationActor === data.session.did}
				{@const target = worldInput}
				{@const handle = selectedWorld && worldHandle(selectedWorld)}
				{#if !inWorld && selectedWorld?.displayName && handle}<p class="m-field__help">
						@{handle}
					</p>{/if}
				{#if membersOnly === false}
					<a
						class="m-button m-button--variant_filled"
						href={resolve('/w/[world]', { world: encodeURIComponent(worldInput) })}
						>View public World</a
					>
				{:else if membersOnly === true && privatePlay && (membership === 'owner' || membership === 'member')}
					{#if table && inWorld}
						<div class="overview">
							<MemberOverview
								converted={table.converted}
								actor={table.actor}
								onDenied={denied}
								world={table.world}
								details={table.details}
								{archived}
								owner={table.owner}
								onplay={() => changePanel('Play')}
							/>
						</div>
					{:else if (!data.tableAvailable && !pausedPanel) || scenesOnly}
						<button
							class="m-button m-button--variant_filled"
							type="button"
							disabled={worldBusy || roster?.isBusy()}
							onclick={() => {
								if (canLeaveWorld()) void run(() => checkWorld(worldInput));
							}}>Find scenes</button
						>
					{:else if loading}<p role="status">Checking World access…</p>
					{:else if data.tableAvailable && !renew}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={() => showTable({ world: worldInput })}>Check World access</button
						>
					{/if}
					{#if !data.tableAvailable && !pausedPanel}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							disabled={worldBusy || roster?.isBusy()}
							onclick={() => {
								if (!canLeaveWorld()) return;
								setupFor = undefined;
								characters = { actor: invitationActor, world: worldInput };
								focusHeading();
							}}><span class="m-icon" aria-hidden="true">person</span>Characters</button
						>
						{#if membership === 'owner'}
							<button
								class="m-button m-button--variant_outline"
								type="button"
								disabled={worldBusy}
								onclick={() => {
									if (!canLeaveWorld()) return;
									setupFor = undefined;
									manage = true;
									focusHeading();
								}}><span class="m-icon" aria-hidden="true">tune</span>Manage World</button
							>
						{/if}
					{/if}
					{#if !choice}
						{#if archived && membership === 'owner'}<p>This World is archived.</p>{/if}
						{#if setupFor}
							<!-- Losing a duty must not discard a draft or an unconfirmed opening. -->
							{#if inWorld && !loading && setupFor !== openingRole}
								<p>Scene setup is paused. Check your World access to continue.</p>
								<button
									type="button"
									class="m-button m-button--variant_outline"
									disabled={worldBusy}
									onclick={() => showTable({ world: worldInput })}>Check World access</button
								>
							{/if}
							<fieldset class="scene-setup" disabled={setupFor !== openingRole}>
								<MemberSceneOpen
									bind:this={sceneSetup}
									actor={data.session.did}
									world={worldInput}
									checkDuty={setupFor === 'delegate' ? checkSceneDuty : undefined}
									onDenied={pausePanel}
									onrecheck={() => run(checkOpeningAccess)}
								/>
							</fieldset>
							<button
								type="button"
								class="m-button m-button--variant_text"
								disabled={worldBusy}
								onclick={() => {
									if (!canLeaveWorld()) return;
									if (pausedPanel) forgetWorld();
									else setupFor = undefined;
									focusHeading();
								}}>Close scene setup</button
							>
						{:else if openingRole}
							<button
								type="button"
								class="m-button m-button--variant_outline"
								disabled={busy || roster?.isBusy()}
								onclick={() => run(checkOpeningAccess)}>Check access to open scenes</button
							>
						{/if}
					{/if}
				{:else if membership === 'owner' || membership === 'member'}
					<p>
						{membersOnly === true
							? 'Members-only scenes are unavailable.'
							: 'We couldn’t check who can read scenes. Refresh membership to try again.'}
					</p>
				{/if}
				{#if !pausedPanel}
					{#key `${target}/${invitationActor}`}
						<Membership
							bind:this={roster}
							privatePortal
							{privatePlay}
							disabled={!!setupFor || (!!openingRole && busy)}
							world={target}
							actor={data.session.did}
							onstatus={(status, policy, readOnly) => {
								if (invitationActor !== data.session?.did || worldInput !== target) return;
								setMembership(status, policy, readOnly);
							}}
						/>
					{/key}
				{/if}
				{#if !inWorld}<button
						class="m-button m-button--variant_text"
						type="button"
						disabled={worldBusy}
						onclick={goBack}>Back to member access</button
					>{/if}
			{:else}
				<!-- Installing the account clears the form. Don't accept input before then. -->
				{@const entryDisabled = busy || writer !== data.session.did}
				{#if !privatePlay}
					<p>
						{data.memberPlay === 'off'
							? 'Members-only scenes aren’t available for this account.'
							: 'We couldn’t check access to members-only scenes. Try again later.'}
					</p>
				{/if}
				{#if resumeAttempt && privatePlay}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						disabled={busy}
						onclick={() => run(returnToScenes)}>Continue to scenes</button
					>
				{/if}
				{#key `${data.session.did}/${data.memberPlay}`}
					<MemberWorlds actor={data.session.did} disabled={entryDisabled} onselect={selectWorld} />
				{/key}
				<h2 class="direct">Have a World ID?</h2>
				<form
					method="post"
					onsubmit={(event) => {
						event.preventDefault();
						void run(() => enterWorld(event.submitter?.getAttribute('value') === 'scenes'));
					}}
				>
					<div class="m-field__root">
						<label class="m-field__label" for="member-world">World DID</label>
						<p id="member-world-help" class="m-field__help">
							Enter the ID shared by the owner to check membership and invitations.
						</p>
						<div class="m-input__root">
							<input
								id="member-world"
								class="m-input__control"
								bind:value={worldInput}
								aria-describedby="member-world-help"
								autocomplete="off"
								autocapitalize="none"
								spellcheck="false"
								maxlength="32"
								required
								disabled={entryDisabled}
							/>
						</div>
					</div>
					<button class="m-button m-button--variant_outline" type="submit" disabled={entryDisabled}
						>Check invitations</button
					>
					{#if privatePlay}
						<p class="m-field__help" id="scene-help">
							Already a member? Look for members-only scenes.
						</p>
						<button
							class="m-button m-button--variant_outline"
							type="submit"
							value="scenes"
							aria-describedby="scene-help"
							disabled={entryDisabled}>Check member access</button
						>
					{/if}
				</form>
			{/if}
		{/if}
		<!-- A failed roster refresh leaves the policy unknown. Keep edits concealed until a fresh overview. -->
		{#if data.session && invitationActor === account && panel === 'Overview' && membersOnly !== false && worldInput && privatePlay}
			{#key `${data.session.did}/${worldInput}`}
				<div hidden={!inWorld}>
					<PlayerNotes
						bind:this={notes}
						actor={data.session.did}
						world={worldInput}
						{archived}
						membersOnly
						concealed={!inWorld}
						onDenied={denied}
					/>
				</div>
			{/key}
		{/if}
		{#if data.session && choice && editChoice === choice.id && privatePlay}
			{@const selected = choice}
			{#key `${data.session.did}/${selected.id}`}
				<div hidden={!inWorld || !scene || panel !== 'Play'}>
					<SceneManagement
						bind:this={sceneEditor}
						actor={data.session.did}
						id={selected.id}
						archived={!!worldArchived}
						disabled={busy || !!composer?.isBusy() || !!turn?.isBusy() || !!loading}
						onArchive={() => (turnArchived = true)}
						onDenied={(status, code) => expireScene(selected.id, code, status)}
						onSaved={() => run(() => viewScene(selected, { kind: 'refresh' }))}
					/>
				</div>
			{/key}
		{/if}
		{#if characters && privatePlay && data.session && data.session.did === characters.actor}
			<MemberCharacters
				bind:this={sheets}
				player={data.session}
				world={characters.world}
				onback={returnToWorld}
			/>
		{/if}
		{#if (!hidden || keepDraft) && privatePlay && data.postingAvailable && data.session}
			{@const selected = postingChoice}
			{@const concealDraft = !showDraft && (hidden || !!composer?.recovering())}
			{#if concealDraft && composer?.recovering()}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => (showDraft = true)}>Show draft text</button
				>
			{/if}
			<div class="composer" hidden={concealDraft}>
				{#key data.session.did}
					<MemberPostControls
						bind:this={composer}
						readerBusy={busy || !!sceneEditor?.isBusy()}
						actor={data.session.did}
						selection={selected?.id ?? null}
						readSelection={scene && choice?.purpose === 'read' && choice.status === 'ready'
							? choice.id
							: undefined}
						archived={!!worldArchived}
						closed={scene?.closed}
						protectedDraft={data.draftAvailable === true}
						concealed={(panel !== 'Play' && !!choice && !hidden) || concealDraft}
						world={inWorld && scene ? table?.world : undefined}
						memberRoles={scene?.memberRoles}
						{pausedSelection}
						onsenderror={expireScene}
						onNotesDenied={() => {
							clearTable();
							pauseScene();
							issue = 'Couldn’t save your notes. Check scene access before resuming them.';
							focusHeading();
						}}
						onrefresh={selected
							? (place) =>
									run(() =>
										viewScene(selected, place ? { kind: 'published', place } : { kind: 'refresh' })
									)
							: undefined}
					/>
				{/key}
			</div>
		{/if}
		{#if !hidden && !table && !scenesOnly && panel !== 'Overview' && data.session && data.tableAvailable && (worldInput || (scene && choice))}
			<div class="recheck">
				{#if loading}<p role="status">Checking World access…</p>
				{:else if !renew}
					<button
						type="button"
						class="m-button m-button--variant_outline"
						disabled={worldBusy}
						onclick={() => showTable(scene && choice ? { id: choice.id } : { world: worldInput })}
						>Check World access</button
					>
				{/if}
				<button
					type="button"
					class="m-button m-button--variant_text"
					disabled={worldBusy}
					onclick={goBack}
				>
					Back to member access
				</button>
			</div>
		{/if}
		{#if !hidden && !choice && checkPending && privatePlay && !composer?.recovering() && !pausedPanel}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				disabled={worldBusy}
				onclick={() => {
					if (canLeaveWorld()) void run(checkRequest);
				}}>Check pending request</button
			>
		{/if}
		{#if renew && data.session}<p>Update permissions for this World.</p>
			<RenewSession actor={data.session.did} />{/if}
		{#if notice}<p role="status">{notice}</p>{/if}
		{#if issue}<p role="alert" class="issue">{issue}</p>{/if}
		<a class="m-button m-button--variant_text" href={resolve('/')}>Back to Home</a>
	</main>
</MemberTheme>

<style>
	.member-page {
		display: grid;
		gap: 16px;
		justify-items: start;
		grid-template-columns: minmax(0, 1fr);
		overflow-wrap: anywhere;
		max-width: 760px;
		padding-top: 28px;
	}
	.member-page.table-page {
		max-width: 1032px;
		padding-top: 12px;
	}
	.overview {
		width: 100%;
		min-width: 0;
	}
	.member-page:has(.private-manager) {
		max-width: 1160px;
	}
	.private-manager,
	.member-page > :global(.m-world__stream) {
		width: 100%;
		min-width: 0;
	}
	.scene-setup,
	.composer:not([hidden]) {
		display: contents;
	}
	.direct {
		margin-top: 8px;
		font: 600 16px/24px var(--font-ui);
	}
	form {
		display: grid;
		gap: 16px;
		justify-items: start;
		width: min(100%, 30rem);
		grid-template-columns: minmax(0, 1fr);
	}
	form > .m-field__root {
		width: 100%;
	}
	.scene-directory {
		display: grid;
		width: 100%;
		gap: 8px;
	}
	.scene-directory h2 {
		font: 600 18px/24px var(--font-ui);
	}
	.scene-directory button {
		text-align: start;
		justify-content: flex-start;
		white-space: normal;
		height: auto;
		padding-block: 12px;
	}
	@media (max-width: 640px) {
		.member-page {
			padding-inline: 8px;
			padding-top: 8px;
		}
	}
	.recheck {
		display: flex;
		gap: 12px;
		flex-wrap: wrap;
	}
	.issue {
		color: var(--danger-ink);
	}
</style>
