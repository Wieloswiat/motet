<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import { postDescriptions } from '#lib/post-images/images.js';
	import Actions from './Actions.svelte';
	import SceneTurn from './SceneTurn.svelte';
	import ScenePost, { postText } from './ScenePost.svelte';
	import ReportForm from '#lib/moderation/ReportForm.svelte';
	import type { Filters, ReportTarget } from '#lib/moderation/api.js';
	import { recordObject } from '#lib/moderation/reading.js';
	import { validReply, type Reply } from './public-draft.js';
	import { nextLane, type Lane } from '@motet/design/engine';
	import SceneNotifications from '#lib/inbox/SceneNotifications.svelte';
	import WorldNav from '../../WorldNav.svelte';
	import { Dialog } from '@ark-ui/svelte/dialog';
	import { resolve } from '$app/paths';
	import { flushSync, getAbortSignal, onDestroy, onMount, tick, untrack } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import {
		at_motet_pilot_createpost,
		at_motet_pilot_post,
		at_motet_pilot_scene,
		at_motet_pilot_setscenecast,
		at_motet_pilot_closescene,
		at_motet_pilot_getscene,
		at_motet_pilot_getpoststatus,
		type at_motet_pilot_querydefs
	} from '@motet/lexicons';
	import { procedure, query, XrpcError } from '#lib/api.js';
	import {
		getPreferences,
		subscribePreferences,
		updatePreferences
	} from '#lib/motet/preferences.js';
	import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
	import { cursorBefore, readPlaces, setPlace, type Place } from '../reading.js';
	import {
		characterLabel,
		decodePost,
		decodeScene,
		visibleCharacter,
		type CastCharacter
	} from '../records.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { playerLabels } from '#lib/components/players.js';
	import { selection as toolSelection } from '#lib/scene-tools/api.js';
	import { sceneControls, type SceneControls } from '../scene-controls.js';
	import SceneCast from '../SceneCast.svelte';
	import PublicComposer from './PublicComposer.svelte';
	import ScenePlacement, { placement, stillAvailable } from './ScenePlacement.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldParam = $derived(encodeURIComponent(data.world.did));

	let scenePage = $state<at_motet_pilot_getscene.GetSceneOutput | null>(
		untrack(() => data.scenePage)
	);

	let posts = $state.raw<at_motet_pilot_querydefs.AdmittedPost[]>(
		untrack(() => data.scenePage?.posts ?? [])
	);

	let cursor = $state<string | undefined>(untrack(() => data.scenePage?.cursor));

	let scene = $derived(
		scenePage ? decodeScene(scenePage.scene, data.world.did, scenePage.characters) : null
	);

	let saved = $state<Place>();
	let saveFailed = $state<Place>();
	let sceneLoading = $state(false);
	let sceneError = $state('');
	let moreLoading = $state(false);
	let moreError = $state('');
	let composer = $state<PublicComposer>();
	let turns = $state<SceneTurn>();
	let hideTurns = $state(false);
	let turnPage = $state.raw<PageProps['data']>();

	// Keep the editor mounted. Only a fresh check for this player can restart member reads.
	onMount(() => {
		const controller = new AbortController();

		const hide = () =>
			flushSync(() => {
				hideTurns = true;
			});

		document.addEventListener(
			'visibilitychange',
			() => {
				if (document.hidden) hide();
			},
			{ signal: controller.signal }
		);

		for (const event of [
			'motet:stale-account',
			'motet:leaving-account',
			'motet:account-check-failed',
			'pagehide'
		]) {
			window.addEventListener(event, hide, { signal: controller.signal });
		}

		const unsubscribe = subscribeAccounts((accounts) => {
			if (data.session) hideTurns = document.hidden || accounts[0]?.did !== data.session.did;
		});

		return () => {
			controller.abort();
			unsubscribe();
		};
	});

	// A safety change closes every row. Keep the report, not permission to show its excerpt.
	let report = $state.raw<{ target: ReportTarget; filters?: Filters }>();

	function closeReport() {
		report = undefined;
	}

	let laneFilter = $state<Lane>('both');

	const lanes = [
		{ id: 'ic', label: 'In character', icon: 'theater_comedy' },
		{ id: 'ooc', label: 'Out of character', icon: 'chat' }
	] as const;

	const scenePath = $derived(
		resolve('/w/[world]/play/[scene]', {
			world: worldParam,
			scene: encodeURIComponent(data.sceneKey)
		})
	);

	let stream = $state<HTMLElement>();
	let downloadIssue = $state('');

	const placeByVersion = $derived.by(() => {
		const byVersion = new SvelteMap<string, Place>();

		for (const post of posts) byVersion.set(`${post.uri}/${post.cid}`, post.place);

		return byVersion;
	});

	function placeOf(target: Reply) {
		return placeByVersion.get(`${target.uri}/${target.cid}`);
	}

	function replyPlace({ value }: at_motet_pilot_querydefs.AdmittedPost) {
		if (!recordObject(value) || !('reply' in value)) return;
		const reply = value.reply;

		return validReply(reply) ? placeOf(reply) : undefined;
	}

	const filtered = $derived(filterPosts(posts));

	function filterPosts(items: at_motet_pilot_querydefs.AdmittedPost[]) {
		return items.flatMap((post) => {
			const content = decodePost(post);
			const lane = content?.register === 'out-of-character' ? 'ooc' : 'ic';

			return laneFilter === 'both' || lane === laneFilter ? [{ post, content }] : [];
		});
	}

	let focusMode = $state(false);
	let closeDialogOpen = $state(false);
	let submitting = $state(false);
	let postStatus = $state('');
	let sceneController: AbortController | null = null;
	let postController: AbortController | null = null;
	let moreController: AbortController | null = null;
	let controlController: AbortController | null = null;
	let controlScope: string | undefined;
	let pageSignal: AbortSignal;

	onDestroy(() => controlController?.abort());

	let castVersion = $state<string>();

	const fields = $derived(
		scene && scenePage?.world.did === data.world.did ? placement(scene, scenePage.world.config) : []
	);

	let editFields = $state.raw<typeof fields>([]);
	let moveTo = $state.raw<at_motet_pilot_setscenecast.Placement>();
	let cast = $state<string[]>([]);
	let characters = $state<CastCharacter[]>([]);
	let picker = $state<SceneCast>();
	let editForm = $state<HTMLFormElement>();
	let editCastButton = $state<HTMLButtonElement | null>(null);
	let controlPending = $state(false);
	let controlError = $state('');
	let controlStatus = $state('');
	let closeAcknowledged = $state(false);
	let closed = $derived(scene?.state === 'closed' || closeAcknowledged);

	// Paging or a turn check can see the archive before the public World page.
	let archived = $derived(
		data.world.config?.archived === true ||
			(data.scenePage?.world?.did === data.world.did &&
				data.scenePage.world.config?.archived === true)
	);

	const readOnly = $derived(scene?.state !== 'open' || closed || archived);

	// Fetch grants after navigation. A post refresh can replace the record
	// without changing the visit or interrupting an edit to the cast.
	const currentScene = $derived(scene?.key);

	const visit = $derived(
		!hideTurns && turnPage === data && data.session && currentScene === data.sceneKey && !readOnly
			? { actor: data.session.did, world: data.world.did }
			: undefined
	);

	let access = $state.raw<{ visit: typeof visit; grants: SceneControls | null }>();
	const grants = $derived(visit && access?.visit === visit ? access.grants : undefined);

	const canMove = $derived(
		grants?.setCast === true && grants.moveScene === true && fields.some((field) => field.editable)
	);

	const staleMove = $derived(
		!!moveTo &&
			(!canMove ||
				castVersion !== scenePage?.scene.cid ||
				!stillAvailable(editFields, scenePage?.world.config, moveTo))
	);

	$effect(() => {
		const request = visit;

		if (!request) return;
		const controller = new AbortController();
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(10_000)]);
		void sceneControls(request.actor, request.world, signal)
			.catch(() => null)
			.then((value) => {
				if (!controller.signal.aborted && request === visit)
					access = { visit: request, grants: value };
			});

		return () => controller.abort();
	});

	let controlOperation = $state<
		| {
				kind: 'cast';
				input: at_motet_pilot_setscenecast.SetSceneCastInput;
				recast: boolean;
				cid?: string;
		  }
		| { kind: 'close'; input: at_motet_pilot_closescene.CloseSceneInput; cid?: string }
		| undefined
	>();

	const writable = $derived(
		data.session &&
			scene?.cast.includes(data.session.did) &&
			!readOnly &&
			controlOperation?.kind !== 'close'
	);

	const turnKey = $derived(
		!hideTurns &&
			turnPage === data &&
			data.session &&
			scene?.turnDays &&
			scene.state === 'open' &&
			!closed &&
			scene.key === data.sceneKey &&
			scenePage?.scene.cid &&
			!controlOperation?.cid
			? JSON.stringify([data.session.did, data.world.did, data.sceneKey, scenePage.scene.cid])
			: undefined
	);

	const currentPlayer = $derived(!archived && turnKey ? turns?.current() : undefined);

	const pollBudget = 20_000;
	const pollInterval = 1_000;

	onMount(() => {
		focusMode = getPreferences().focus;
		recordRecentWorld(data.world);

		return subscribePreferences((prefs) => {
			focusMode = prefs.focus;
		});
	});

	$effect(() => {
		pageSignal = getAbortSignal();
		const initialPage = data.scenePage;
		const actor = data.world.did;
		const sceneKey = data.sceneKey;
		saved = data.session
			? readPlaces(data.session.did).find(
					(entry) => entry.world === actor && entry.scene === sceneKey
				)
			: undefined;
		saveFailed = undefined;
		closeReport();
		laneFilter = 'both';
		downloadIssue = '';
		scenePage = initialPage;
		// Don't request turns for the previous page while navigation replaces its projection.
		turnPage = data;
		posts = initialPage?.posts ?? [];
		cursor = initialPage?.cursor;
		sceneError = '';
		moreError = '';
		postStatus = '';
		submitting = false;
		moreLoading = false;
		// A link to another place in the same scene changes the page, not
		// the identity of an unresolved cast change or close request.
		const scope = JSON.stringify([data.session?.did, actor, sceneKey]);

		if (controlScope !== scope) {
			controlScope = scope;
			controlController?.abort();
			castVersion = undefined;
			moveTo = undefined;
			editFields = [];
			cast = [];
			characters = [];
			controlPending = false;
			controlError = '';
			controlStatus = '';
			controlOperation = undefined;
			closeAcknowledged = false;
			closeDialogOpen = false;
		}

		if (!initialPage) startScenePoll(actor, sceneKey);

		return () => {
			sceneController?.abort();
			postController?.abort();
			moreController?.abort();
		};
	});

	function atPlace(mark: Place | undefined, place: Place): boolean {
		return mark?.epoch === place.epoch && mark.seq === place.seq;
	}

	function togglePlace(place: Place, unread: boolean): void {
		if (!data.session) return;
		const next = !unread && atPlace(saved, place) ? null : place;

		if (!setPlace(data.session.did, data.world.did, data.sceneKey, next)) {
			saveFailed = place;

			return;
		}

		saveFailed = undefined;
		saved = next ?? undefined;
	}

	// Bind the original source only to posts actually revealed by SafePost.
	const sources = new WeakMap<Element, string>();

	function download() {
		if (!stream || !scene) return;
		// A muted, unopened or filtered post must not enter the file. Do not fetch extra pages.
		const lines = [scene.title, new URL(scenePath, location.origin).href];

		for (const article of stream.querySelectorAll('article')) {
			const prose = article.querySelector('.m-post__body');
			const source = sources.get(article);

			if (
				!prose ||
				!source ||
				article.closest('details:not([open])') ||
				!article.getClientRects().length
			)
				continue;
			lines.push(
				'',
				`${article.getAttribute('aria-label')} · ${article.querySelector('time')?.textContent}`,
				source
			);
		}

		if (lines.length === 2) {
			downloadIssue = 'There are no visible posts to save.';

			return;
		}

		downloadIssue = '';
		const link = document.createElement('a');
		link.download = 'motet-scene.txt';
		link.href = URL.createObjectURL(
			new Blob([lines.join('\n')], { type: 'text/plain;charset=utf-8' })
		);
		link.click();
		window.setTimeout(() => URL.revokeObjectURL(link.href), 1000);
	}

	function pause(ms: number, signal: AbortSignal): Promise<void> {
		return new Promise((resolve) => {
			if (signal.aborted) {
				resolve();

				return;
			}

			const timer = window.setTimeout(finish, ms);

			function finish(): void {
				window.clearTimeout(timer);
				signal.removeEventListener('abort', finish);
				resolve();
			}

			signal.addEventListener('abort', finish, { once: true });
		});
	}

	async function getPage(
		actor: string,
		sceneKey: string,
		pageCursor: string | undefined,
		signal: AbortSignal,
		deadline: number,
		limit = 100
	): Promise<at_motet_pilot_getscene.GetSceneOutput> {
		const boundedFetch: typeof fetch = (input, init) =>
			fetch(input, {
				...init,
				signal: AbortSignal.any([signal, AbortSignal.timeout(Math.max(1, deadline - Date.now()))])
			});

		const result = await query<at_motet_pilot_getscene.GetSceneOutput>(
			boundedFetch,
			at_motet_pilot_getscene.GetSceneNsid,
			{ actor, scene: sceneKey, limit, cursor: pageCursor ?? cursorBefore(data.from) }
		);

		if (!signal.aborted && result.world?.did === actor && result.world.config?.archived)
			archived = true;

		return result;
	}

	function startScenePoll(actor: string, sceneKey: string): void {
		sceneController?.abort();
		const controller = new AbortController();
		sceneController = controller;
		sceneLoading = true;
		sceneError = '';
		void waitForScene(actor, sceneKey, controller.signal);
	}

	async function waitForScene(actor: string, sceneKey: string, signal: AbortSignal): Promise<void> {
		const deadline = Date.now() + pollBudget;

		while (!signal.aborted && Date.now() < deadline) {
			try {
				const result = await getPage(actor, sceneKey, undefined, signal, deadline);

				if (signal.aborted) return;
				scenePage = result;
				posts = result.posts;
				cursor = result.cursor;
				sceneLoading = false;

				return;
			} catch (cause) {
				if (signal.aborted) return;

				if (Date.now() >= deadline) break;

				if (!(cause instanceof XrpcError && cause.status === 404)) {
					sceneError = cause instanceof Error ? cause.message : 'Could not load this scene.';
					sceneLoading = false;

					return;
				}
			}

			await pause(Math.min(pollInterval, Math.max(0, deadline - Date.now())), signal);
		}

		if (!signal.aborted) {
			sceneLoading = false;
			sceneError =
				'The scene is not available yet. It may still be appearing, or it may not exist. Try again.';
		}
	}

	async function loadMore(): Promise<void> {
		if (!cursor || moreLoading) return;
		moreController?.abort();
		const controller = new AbortController();
		moreController = controller;
		moreLoading = true;
		moreError = '';

		try {
			const result = await getPage(
				data.world.did,
				data.sceneKey,
				cursor,
				controller.signal,
				Date.now() + pollBudget
			);

			if (controller.signal.aborted) return;
			posts = [...posts, ...result.posts];
			cursor = result.cursor;
		} catch (cause) {
			if (!controller.signal.aborted)
				moreError = cause instanceof Error ? cause.message : 'Could not load more posts.';
		} finally {
			if (!controller.signal.aborted) moreLoading = false;
		}
	}

	function refusal(reason?: string) {
		return reason === 'InvalidCharacter'
			? 'The World refused the speaker or requested roll. The post may still be public on your account.'
			: `Refused: ${reason ?? 'No reason was provided.'}`;
	}

	async function waitForPost(
		actor: string,
		sceneKey: string,
		uri: string,
		cid: string,
		admitted: boolean,
		onadmitted: () => void,
		ondenied: () => void,
		signal: AbortSignal
	): Promise<void> {
		const deadline = Date.now() + pollBudget;
		let lastError = '';

		while (!signal.aborted && Date.now() < deadline) {
			try {
				if (!admitted) {
					const boundedFetch: typeof fetch = (input, init) =>
						fetch(input, {
							...init,
							signal: AbortSignal.any([
								signal,
								AbortSignal.timeout(Math.max(1, deadline - Date.now()))
							])
						});

					const status = await query<at_motet_pilot_getpoststatus.GetPostStatusOutput>(
						boundedFetch,
						at_motet_pilot_getpoststatus.GetPostStatusNsid,
						{ uri }
					);

					if (signal.aborted) return;

					if (status.uri !== uri || status.cid !== cid)
						throw new Error('Post status refers to a different version.');

					if (status.status === 'refused') {
						ondenied();
						postStatus = refusal(status.reason);

						return;
					}

					if (status.status === 'failed') {
						ondenied();
						postStatus = `Admission failed: ${status.reason ?? 'No reason was provided.'}`;

						return;
					}

					if (status.status === 'admitted') {
						admitted = true;
						onadmitted();
						postStatus = 'Admitted. Waiting for the post to appear in the scene.';
					}
				}

				let pageCursor: string | undefined;
				let found = false;
				const collected: at_motet_pilot_querydefs.AdmittedPost[] = [];

				do {
					const result = await getPage(actor, sceneKey, pageCursor, signal, deadline);

					if (signal.aborted) return;
					collected.push(...result.posts);
					found = result.posts.some((post) => post.uri === uri && post.cid === cid);

					if (result.cursor && result.cursor === pageCursor)
						throw new Error('Invalid post cursor.');
					pageCursor = result.cursor;
					scenePage = result;
				} while (pageCursor && !found && Date.now() < deadline);

				posts = collected;
				cursor = pageCursor;

				if (found) {
					if (!admitted) onadmitted();
					postStatus = 'Admitted. Your post is now in the scene.';

					return;
				}

				lastError = '';
			} catch (cause) {
				if (signal.aborted) return;

				if (cause instanceof XrpcError && cause.status === 401) {
					window.dispatchEvent(new Event('motet:stale-account'));
					postStatus = 'Check your account and the scene before posting again.';

					return;
				}

				if (cause instanceof XrpcError && [403, 404].includes(cause.status)) ondenied();
				lastError = cause instanceof Error ? cause.message : 'Could not check the scene.';
			}

			await pause(Math.min(pollInterval, Math.max(0, deadline - Date.now())), signal);
		}

		if (!signal.aborted) {
			const detail = lastError ? ` Last check: ${lastError}` : '';
			postStatus = admitted
				? `Admitted, but the post has not appeared in the scene yet. Check back later; do not post it again.${detail}`
				: `Pending admission. The post has not appeared yet; it may still be pending or may have been refused. Check back later; do not post it again.${detail}`;
		}
	}

	let castHandles = $state.raw<Map<string, string>>(new Map());

	$effect(() => {
		castHandles = new Map();
		const actor = data.session?.did;

		if (!actor || !scene) return;
		const controller = new AbortController();
		void playerLabels(
			actor,
			scene.cast.filter((member) => member !== actor),
			controller.signal
		).then((handles) => {
			if (!controller.signal.aborted) castHandles = handles;
		});

		return () => controller.abort();
	});

	const authorHandles = $derived.by(() => {
		const labels = new SvelteMap<string, string>();

		for (const { author, authorHandle } of posts) {
			if (authorHandle && authorHandle !== 'handle.invalid') labels.set(author, authorHandle);
		}

		if (data.session && data.session.handle !== 'handle.invalid')
			labels.set(data.session.did, data.session.handle);

		return labels;
	});

	function playerName(did: string): string {
		const handle = authorHandles.get(did) ?? castHandles.get(did);

		return handle ? `@${handle}` : `Player · ${did.slice(-8)}`;
	}

	const roles = $derived(Map.groupBy(scene?.characters ?? [], (role) => role.author));

	// Even an empty scene can have NPCs and roll requests. Don't wait for
	// edit permissions to start checking what this player can see.
	const safetyActor = $derived(
		posts.length ||
			(visit && toolSelection(visit.actor, visit.world, data.sceneKey)) ||
			(!readOnly && grants?.exactPublicEdits) ||
			(castVersion && grants?.characterCast) ||
			scene?.characters?.some((role) => role.author !== data.session?.did)
			? data.session?.did
			: undefined
	);

	function castName(did: string, filters: Filters | undefined) {
		const names = roles
			.get(did)
			?.filter((role) => visibleCharacter(role, data.session?.did, filters))
			.map(characterLabel);

		return names?.length ? `${names.join(', ')} · ${playerName(did)}` : playerName(did);
	}

	const prefs = localPreferences();

	function editCast(moving: boolean): void {
		if (!scene || !scenePage) return;
		// Posting can refresh the scene while the editor still shows the previous cast.
		castVersion = scenePage.scene.cid;
		moveTo = undefined;
		editFields = fields;
		cast = [...new Set(scene.cast)];
		characters = scene.characters ?? [];
		void tick().then(() =>
			editForm?.querySelector<HTMLElement>(moving ? 'select' : 'input')?.focus()
		);
	}

	function cancelCastEdit(): void {
		castVersion = undefined;
		moveTo = undefined;
		controlError = '';
		controlStatus = '';
		void tick().then(() => editCastButton?.focus());
	}

	function saveCast(event: SubmitEvent): void {
		event.preventDefault();

		if (
			readOnly ||
			!castVersion ||
			staleMove ||
			!grants?.setCast ||
			controlOperation ||
			controlPending ||
			!canLeaveEditor() ||
			!picker?.includePlayer()
		)
			return;

		// A move alone must not clear a selected NPC or roll from the composer.
		const recast =
			castVersion !== scenePage?.scene.cid ||
			!scene ||
			cast.length !== scene.cast.length ||
			cast.some((did, i) => did !== scene?.cast[i]) ||
			characters.length !== (scene.characters?.length ?? 0) ||
			characters.some(({ uri }, i) => uri !== scene?.characters?.[i].uri);

		if (!recast && !moveTo) {
			controlStatus = 'No changes to save.';

			return;
		}

		controlOperation = {
			kind: 'cast',
			recast,
			input: {
				world: data.world.did,
				scene: data.sceneKey,
				op: crypto.randomUUID(),
				swapRecord: castVersion,
				moveTo,
				cast: [...cast],
				characters: grants.characterCast === true ? characters.map(({ uri }) => uri) : undefined
			}
		};
		void runControl();
	}

	function canLeaveEditor() {
		return window.dispatchEvent(new Event('motet:changing-lanes', { cancelable: true }));
	}

	function confirmCloseScene(): void {
		closeDialogOpen = false;

		if (readOnly || !canLeaveEditor() || (composer && !composer.canLeaveNotes())) return;

		if (
			composer?.hasText() &&
			!window.confirm('Closing the scene will remove the text in your editor. Close anyway?')
		)
			return;

		if (!scenePage || !grants?.close || controlOperation || controlPending) return;
		controlOperation = {
			kind: 'close',
			input: {
				world: data.world.did,
				scene: data.sceneKey,
				op: crypto.randomUUID(),
				swapRecord: scenePage.scene.cid
			}
		};
		void runControl();
	}

	async function saveControl(
		method: string,
		input:
			at_motet_pilot_setscenecast.SetSceneCastInput | at_motet_pilot_closescene.CloseSceneInput,
		signal: AbortSignal
	): Promise<at_motet_pilot_closescene.CloseSceneOutput> {
		// A timed-out write may have committed. Only the exact request may be retried.
		return procedure<typeof input, at_motet_pilot_closescene.CloseSceneOutput>(
			method,
			input,
			AbortSignal.any([signal, AbortSignal.timeout(pollBudget)]),
			data.session?.did
		);
	}

	async function checkMove(
		input: at_motet_pilot_setscenecast.SetSceneCastInput,
		retry: boolean,
		signal: AbortSignal
	) {
		const request = visit;

		if (!request || document.hidden || !input.moveTo) return false;

		// An earlier write with a lost reply may itself have advanced the scene.
		// Only the first send needs a matching projection. The host checks every swap.
		const [fresh, page] = await Promise.all([
			sceneControls(request.actor, request.world, signal),
			retry
				? undefined
				: getPage(input.world, input.scene, undefined, signal, Date.now() + pollBudget, 1)
		]);

		if (signal.aborted || request !== visit || document.hidden) return false;
		access = { visit: request, grants: fresh };

		if (
			!fresh.setCast ||
			fresh.moveScene !== true ||
			(input.characters && fresh.characterCast !== true)
		)
			return false;

		return (
			retry ||
			(!!page &&
				!staleMove &&
				page.world.did === input.world &&
				page.scene.uri === scenePage?.scene.uri &&
				page.scene.cid === input.swapRecord &&
				stillAvailable(editFields, page.world.config, input.moveTo))
		);
	}

	async function runControl(retry = false): Promise<void> {
		const operation = controlOperation;

		if (!operation || controlPending || (retry && !canLeaveEditor())) return;
		controlController?.abort();
		const controller = new AbortController();
		controlController = controller;
		controlPending = true;
		controlError = '';
		controlStatus = operation.cid
			? 'Waiting for the scene update to appear…'
			: 'Saving scene changes…';

		const move = operation.kind === 'cast' ? operation.input.moveTo : undefined;
		const uri = `at://${operation.input.world}/${at_motet_pilot_scene.SceneNsid}/${operation.input.scene}`;
		let dispatched = false;

		try {
			if (!operation.cid) {
				if (operation.kind === 'cast' && move) {
					const request = visit;

					const signal = AbortSignal.any([
						controller.signal,
						pageSignal,
						AbortSignal.timeout(pollBudget)
					]);

					if (
						!(await checkMove(operation.input, retry, signal)) ||
						signal.aborted ||
						request !== visit
					)
						throw new Error('Could not confirm the move. Check the scene and your permissions.');
				}

				dispatched = true;

				const result = await saveControl(
					operation.kind === 'cast'
						? at_motet_pilot_setscenecast.SetSceneCastNsid
						: at_motet_pilot_closescene.CloseSceneNsid,
					operation.input,
					controller.signal
				);

				if (controller.signal.aborted) return;

				if (move && (result.scene !== operation.input.scene || result.uri !== uri || !result.cid))
					throw new Error('Could not confirm the move.');
				operation.cid = result.cid;

				if (operation.kind === 'close') closeAcknowledged = true;
			}

			controlStatus = 'Saved. Waiting for the scene update to appear…';
			const deadline = Date.now() + pollBudget;

			while (!controller.signal.aborted && Date.now() < deadline) {
				// Navigation cancels only this read. Keep checking the saved CID at the new place.
				const signal = AbortSignal.any([controller.signal, pageSignal]);

				let result: at_motet_pilot_getscene.GetSceneOutput;

				try {
					result = await getPage(
						operation.input.world,
						operation.input.scene,
						undefined,
						signal,
						deadline
					);
				} catch (cause) {
					if (signal.aborted) continue;
					throw cause;
				}

				if (signal.aborted) continue;

				if (result.scene.cid === operation.cid) {
					if (move) {
						const updated = decodeScene(result.scene, operation.input.world);

						if (
							result.world.did !== operation.input.world ||
							result.scene.uri !== uri ||
							!updated ||
							editFields.some(
								({ axis, assigned }) => (move[axis] ?? assigned ?? '') !== (updated[axis] ?? '')
							)
						)
							throw new Error('The saved scene does not match your move.');
					}

					// A cast edit or close must not rewind posts loaded beyond the first page.
					scenePage = result;
					controlOperation = undefined;
					castVersion = undefined;
					moveTo = undefined;
					controlStatus =
						operation.kind === 'close' ? 'Scene closed.' : move ? 'Scene moved.' : 'Cast updated.';

					return;
				}

				await pause(Math.min(pollInterval, Math.max(0, deadline - Date.now())), controller.signal);
			}

			if (!controller.signal.aborted)
				throw new Error(
					'Your change was saved, but its version is not visible. It may be delayed or another editor may have made a later change. Reload to see the current scene.'
				);
		} catch (cause) {
			if (!controller.signal.aborted) {
				controlStatus = '';

				if (cause instanceof XrpcError && cause.status === 401)
					window.dispatchEvent(new Event('motet:stale-account'));

				// A refusal after a lost reply can't settle the original attempt.
				if (
					move &&
					!retry &&
					!operation.cid &&
					(!dispatched || (cause instanceof XrpcError && cause.error === 'SceneMoveUnavailable'))
				) {
					controlOperation = undefined;
					controlError = dispatched
						? 'Move not sent. This World does not support moving scenes.'
						: 'Move not sent. Check the scene and your permissions.';

					return;
				}

				if (
					!retry &&
					!operation.cid &&
					cause instanceof XrpcError &&
					cause.error === 'InvalidSwap' &&
					cause.status === 400
				) {
					controlOperation = undefined;
					controlError = 'The scene changed. Your changes weren’t saved.';

					return;
				}

				const detail = cause instanceof Error ? cause.message : 'Could not update this scene.';
				controlError = `${detail} ${operation.cid ? 'Retry checking the saved update.' : 'Retry sends the same scene change, not a new operation.'}`;
			}
		} finally {
			if (!controller.signal.aborted) controlPending = false;
		}
	}

	async function createPost(
		draft: at_motet_pilot_createpost.CreatePostInput,
		onadmitted: () => void,
		onunsent: (character?: boolean) => void,
		ondenied: () => void
	): Promise<void> {
		if (
			!data.session ||
			draft.author !== data.session.did ||
			draft.world !== data.world.did ||
			draft.scene !== data.sceneKey ||
			!writable ||
			controlOperation ||
			controlPending ||
			submitting ||
			moreLoading ||
			!draft.body.trim()
		)
			return;

		postController?.abort();
		const controller = new AbortController();
		postController = controller;
		submitting = true;
		postStatus = '';

		try {
			const result = await procedure<
				at_motet_pilot_createpost.CreatePostInput,
				at_motet_pilot_createpost.CreatePostOutput
			>(at_motet_pilot_createpost.CreatePostNsid, draft, controller.signal, draft.author);

			if (controller.signal.aborted) return;

			if (result.status === 'refused') {
				ondenied();
				postStatus = refusal(result.reason);

				return;
			}

			if (result.status === 'failed') {
				ondenied();
				postStatus = `Admission failed: ${result.reason ?? 'No reason was provided.'}`;

				return;
			}

			if (result.status !== 'admitted' && result.status !== 'pending') {
				postStatus =
					'The AppView returned an unrecognized admission status. Check the scene before posting again.';

				return;
			}

			if (
				result.uri !== `at://${draft.author}/${at_motet_pilot_post.PostNsid}/${draft.op}` ||
				!result.cid
			)
				throw new Error('Post receipt refers to a different operation.');

			function admitted() {
				onadmitted();
				turns?.refresh();
			}

			if (result.status === 'admitted') admitted();

			postStatus =
				result.status === 'admitted'
					? 'Admitted. Waiting for the post to appear in the scene.'
					: 'Pending admission. Waiting for the post to appear in the scene.';
			await waitForPost(
				data.world.did,
				data.sceneKey,
				result.uri,
				result.cid,
				result.status === 'admitted',
				admitted,
				ondenied,
				controller.signal
			);
		} catch (cause) {
			if (controller.signal.aborted) return;

			const error = cause instanceof XrpcError ? cause : undefined;

			if (error?.status === 401) window.dispatchEvent(new Event('motet:stale-account'));
			else if (error && [400, 403, 404, 409].includes(error.status)) ondenied();

			if (
				error?.status === 409 &&
				['PublicPostNotSent', 'CharacterNotSent'].includes(error.error)
			) {
				onunsent(error.error === 'CharacterNotSent');
			} else if (error?.status === 400 && error.error === 'InvalidCharacter') {
				postStatus =
					draft.npc || draft.rollPrompt
						? 'Check for an earlier post, then review the speaker and any requested roll.'
						: 'The cast changed. Check for an earlier post before choosing an assigned character.';
			} else if (error?.status === 503 && error.error === 'PublicPostQueued') {
				postStatus =
					'Your post is still queued. Motet will retry automatically. Don’t post it again.';
			} else if (error?.status === 409 && error.error === 'PublicPostingClosed') {
				postStatus = 'Posting is closed. Wait for the World to reopen before retrying this post.';
			} else {
				postStatus =
					cause instanceof Error ? `Could not post: ${cause.message}` : 'Could not post.';
			}
		} finally {
			if (!controller.signal.aborted) submitting = false;
		}
	}

	function toggleFocusMode(): void {
		focusMode = updatePreferences({ focus: !focusMode }).focus;
	}
</script>

<svelte:head>
	<title>{scene ? `${scene.title} · Motet` : 'Scene · Motet'}</title>
</svelte:head>

{#snippet identity(did: string)}
	<details class="account">
		<summary><bdi>{playerName(did)}</bdi></summary>
		<a
			href={resolve('/profile/[author]', { author: encodeURIComponent(did) })}
			data-sveltekit-preload-data="false"><bdi>{did}</bdi></a
		>
	</details>
{/snippet}

{#snippet laneButtons()}
	<div class="m-lanes__root" role="group" aria-label="Filter posts by lane" data-value={laneFilter}>
		{#each lanes as lane (lane.id)}
			<button
				class="m-lanes__item"
				type="button"
				data-lane={lane.id}
				aria-pressed={laneFilter === 'both' || laneFilter === lane.id}
				aria-label={lane.label}
				title={lane.label}
				onclick={() => {
					if (canLeaveEditor()) laneFilter = nextLane(laneFilter, lane.id);
				}}
			>
				<span class="m-icon" aria-hidden="true">{lane.icon}</span>
			</button>
		{/each}
	</div>
{/snippet}

{#snippet face(member: string, filters: Filters | undefined)}
	{@const label = castName(member, filters)}
	<span
		class="m-avatar m-avatar--kind_{roles.has(member) ? 'character' : 'account'} m-avatar--size_sm"
		aria-hidden="true"
		title={label}>{Array.from(label.replace(/^@/, ''))[0]?.toUpperCase()}</span
	>
{/snippet}

<div class="m-world__root">
	<main class="m-world__page scene-page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} {archived} current="All scenes" />
		{#key data.session?.did}
			<SafetyReader
				actor={safetyActor}
				page={data}
				items={posts}
				onfailure={closeReport}
				{children}
			/>
		{/key}
	</main>

	{#snippet children(checked: typeof posts | undefined, filters: Filters | undefined)}
		{#if !scenePage}
			<section class="state-card">
				<h1>Scene is appearing</h1>
				{#if sceneLoading}<p role="status">Waiting for this scene…</p>{/if}
				{#if sceneError}
					<div
						class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
						role="alert"
					>
						<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
						<div class="m-alert__content">
							<div class="m-alert__description">{sceneError}</div>
						</div>
					</div>
					<button
						type="button"
						class="m-button m-button--variant_outline"
						onclick={() => startScenePoll(data.world.did, data.sceneKey)}>Try again</button
					>
				{/if}
			</section>
		{:else if !scene}
			<section class="state-card">
				<h1>Scene unavailable</h1>
				<div
					class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
					role="alert"
				>
					<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
					<div class="m-alert__content">
						<div class="m-alert__description">
							This scene cannot be displayed because its record is invalid.
						</div>
					</div>
				</div>
			</section>
		{:else}
			<header class="m-world__sceneHeader scene-header">
				<div class="scene-heading">
					<h1 class="m-world__sceneTitle m-flanked" dir="auto">{scene.title}</h1>
					{#if data.session}<SceneNotifications
							did={data.session.did}
							world={data.world.did}
							scene={data.sceneKey}
						/>{/if}
					<Actions label="Scene actions" path={scenePath}>
						{#snippet children(close)}
							<button
								type="button"
								class="m-menu__item"
								onclick={() => {
									download();
									close();
								}}><span class="m-icon" aria-hidden="true">download</span>Save as a file</button
							>
							<p class="m-field__help">Only visible posts on this page.</p>
							<a class="m-menu__item" href={resolve('/w/[world]/play', { world: worldParam })}
								><span class="m-icon" aria-hidden="true">forum</span>Back to scenes</a
							>
						{/snippet}
					</Actions>
				</div>
				{#each fields as { axis, assigned, label, current } (axis)}
					{#if assigned}
						<p class="status-note assignment">
							{label} · <bdi>{current?.name ?? 'Name unavailable'}</bdi>{current?.archived
								? ' (archived)'
								: ''}
						</p>
					{/if}
				{/each}
				<div class="m-world__sceneFields">
					<span class="m-meta"
						><span class="m-icon m-icon--sm" aria-hidden="true">public</span>Public · {closed
							? 'closed'
							: archived
								? 'read only'
								: scene.state}</span
					>
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						aria-pressed={focusMode}
						onclick={toggleFocusMode}>{focusMode ? 'Exit focus' : 'Focus'}</button
					>
					{@render laneButtons()}
				</div>
				{#if !focusMode}<a class="cast-strip" href="#cast-heading">
						{#each scene.cast.slice(0, 4) as member, index (index)}{@render face(
								member,
								filters
							)}{/each}
						{#if currentPlayer}
							<span class="m-flag m-flag--kind_turn"
								>{#if currentPlayer === data.session?.did}Your turn{:else}<bdi
										>{castName(currentPlayer, filters)}</bdi
									> is up{/if}</span
							>
						{:else}Cast · {scene.cast.length}{/if}
					</a>{/if}
				{#if downloadIssue}<p role="alert" class="m-field__help">{downloadIssue}</p>{/if}
				{#if data.from || saved || posts.length > 1}
					<div class="reading-tools">
						{#if data.from}<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve('/w/[world]/play/[scene]', {
									world: worldParam,
									scene: encodeURIComponent(data.sceneKey)
								})}>From the beginning</a
							>{/if}
						{#if data.session && saved && !atPlace(data.from, saved)}
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve(`/w/[world]/play/[scene]?from=${saved.epoch}:${saved.seq}`, {
									world: worldParam,
									scene: encodeURIComponent(data.sceneKey)
								})}>Resume at place {saved.seq + 1} · epoch {saved.epoch}</a
							>
						{/if}
						{#if filtered.length > 1}<a
								class="m-button m-button--variant_text m-button--size_sm"
								href="#latest-post">{cursor ? 'Jump to last loaded post' : 'Jump to latest'}</a
							>{/if}
					</div>
				{/if}
			</header>

			<div class="m-world__layout scene-layout">
				<div class="m-world__stream scene-stream" data-show={laneFilter}>
					<section bind:this={stream} aria-labelledby="posts-heading" class="posts-section">
						<h2 id="posts-heading" class="m-visually-hidden">Admitted posts</h2>
						{#if data.from && (!posts.length || !atPlace(data.from, posts[0].place))}
							<p class="empty-note">
								That place is no longer visible. {posts.length
									? 'Showing the next post.'
									: 'There are no later posts.'}
							</p>
						{:else if posts.length === 0}
							<p class="empty-note">No posts have been admitted yet.</p>
						{/if}
						{#if posts.length}
							{#if report && report.target.actor === data.session?.did}
								<ReportForm
									{...report.target}
									checking={!filters}
									showExcerpt={report.filters === filters}
									close={closeReport}
								/>
							{/if}
							{@const visible = checked === posts ? filtered : filterPosts(checked ?? [])}
							{#if checked && !visible.length}<p class="empty-note">
									No posts in this lane on this page.
								</p>{/if}
							{#each visible as { post, content }, index (`${post.uri}:${post.cid}:${index}`)}
								<div
									class="post-place"
									id={index === visible.length - 1 ? 'latest-post' : undefined}
								>
									<SafePost
										author={post.author}
										text={filters?.words.length
											? [
													post.authorName,
													content?.characterKey && post.characterName,
													content?.body,
													content && postText(content.body, content.register),
													...postDescriptions(post.value)
												].join(' ')
											: ''}
										record={post.value}
									>
										{#if atPlace(saved, post.place)}
											<div class="new-line" role="separator">Your saved place</div>
										{:else if index}
											<div class="m-divider__root" role="separator">
												<span class="m-divider__line"></span><span class="m-divider__motif"
												></span><span class="m-divider__line"></span>
											</div>
										{/if}
										{#if content}
											<ScenePost
												{sources}
												{post}
												{content}
												actor={data.session?.did}
												{identity}
												{filters}
												safe={!hideTurns && turnPage === data && !!filters}
												worldDid={data.world.did}
												sceneKey={data.sceneKey}
												editable={!!writable &&
													grants?.exactPublicEdits === true &&
													!controlPending}
												author={playerName(post.author)}
												date={prefs.dateLabel(content.createdAt)}
												marked={atPlace(saved, post.place)}
												failed={atPlace(saveFailed, post.place)}
												save={(unread) => togglePlace(post.place, unread)}
												onreport={(target) => (report = { target, filters })}
												path={`${scenePath}?from=${post.place.epoch}:${post.place.seq}`}
												parent={replyPlace(post)}
												target={{
													world: worldParam,
													scene: encodeURIComponent(data.sceneKey)
												}}
												reply={writable
													? (quote) =>
															composer?.answer(
																post,
																quote ? postText(content.body, content.register) : undefined
															)
													: undefined}
											/>
										{:else}
											<p class="empty-note">
												This admitted post cannot be displayed because its record is invalid.
											</p>
										{/if}
									</SafePost>
								</div>
							{/each}
						{/if}
						{#if cursor}
							<div class="more-wrap">
								<button
									type="button"
									class="m-button m-button--variant_outline"
									onclick={loadMore}
									disabled={moreLoading || submitting}
								>
									{moreLoading ? 'Loading…' : 'Load more posts'}
								</button>
							</div>
						{/if}
						{#if moreError}
							<div
								class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
								role="alert"
							>
								<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
								<div class="m-alert__content">
									<div class="m-alert__description">Could not load more posts: {moreError}</div>
								</div>
							</div>
						{/if}
					</section>

					<section id="compose-heading" aria-labelledby="compose-title" class="compose-section">
						<h2 id="compose-title" class="m-visually-hidden">
							{archived ? 'Post drafts' : 'Write a post'}
						</h2>
						{#if closed}
							<p class="empty-note" role="status">
								This scene is closed. New posts are not accepted.
							</p>
						{:else if scene.state !== 'open'}
							<p class="empty-note" role="status">This scene isn't open for posting.</p>
						{/if}
						{#if !closed && controlOperation?.kind === 'close'}
							<p class="empty-note" role="status">
								A close request is unresolved. {archived
									? 'Retry the scene change.'
									: 'Retry the scene change before posting.'}
							</p>
						{:else if data.session}
							{#if !readOnly && !scene.cast.includes(data.session.did)}
								<p class="empty-note">Only cast members can post. Ask the owner to add you.</p>
							{/if}
							{#key JSON.stringify([data.session.did, data.world.did, data.sceneKey])}
								<PublicComposer
									bind:this={composer}
									{placeOf}
									characters={scene.characters}
									requestedCharacter={data.requestedCharacter}
									player={playerName(data.session.did)}
									closed={!writable}
									{archived}
									managementOnly={!readOnly && !writable}
									author={data.session.did}
									world={data.world.did}
									scene={data.sceneKey}
									castPending={controlOperation?.kind === 'cast' && controlOperation.recast}
									blocked={submitting ||
										moreLoading ||
										controlPending ||
										(controlOperation?.kind === 'cast' && !controlOperation.recast)}
									filters={visit && checked === posts ? filters : undefined}
									exactPublicEdits={grants?.exactPublicEdits === true}
									mentionCast={scene.cast}
									mentionName={playerName}
									onpost={createPost}
								/>
							{/key}
						{:else if !readOnly}
							<div class="anon-box">
								<p class="empty-note">Sign in to write a post.</p>
								<a
									class="m-button m-button--variant_outline m-button--size_sm"
									href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}
									>Sign in</a
								>
							</div>
						{/if}
						{#if postStatus}<p class="status-note" role="status">{postStatus}</p>{/if}
					</section>
				</div>

				<aside class="scene-rail" aria-label="Scene details">
					<div class="m-world__railLanes"><span>Posts</span>{@render laneButtons()}</div>
					<section class="rail-card" aria-labelledby="cast-heading">
						<h2 id="cast-heading" class="rail-title">Cast</h2>
						<ul class="cast-list">
							{#each scene.cast as member, index (`${member}:${index}`)}
								<li class="cast-member">
									{@render face(member, filters)}
									<div class="cast-names">
										{#each roles.get(member) ?? [] as role (role.uri)}
											{#if !visibleCharacter(role, data.session?.did, filters)}
												<span>Hidden character</span>
											{:else if role.name}
												<a
													href={resolve('/characters/public/[author]/[rkey]', {
														author: encodeURIComponent(member),
														rkey: role.uri.split('/')[4]
													})}><bdi>{role.name}</bdi></a
												>
											{:else}
												<span>{characterLabel(role)}</span>
											{/if}
										{/each}
										{@render identity(member)}
									</div>
									{#if member === currentPlayer}
										<span class="m-flag m-flag--kind_turn"
											>{member === data.session?.did ? 'Your turn' : 'Up next'}</span
										>
									{:else if member === scene.openedBy}<span>Opener</span>{/if}
								</li>
							{/each}
						</ul>
						{#if turnKey && data.session && scene.turnDays}
							{#key turnKey}
								<SceneTurn
									bind:this={turns}
									{archived}
									onarchive={() => (archived = true)}
									actor={data.session.did}
									world={data.world.did}
									scene={data.sceneKey}
									cid={scenePage.scene.cid}
									days={scene.turnDays}
									cast={scene.cast}
									playerName={(did) => castName(did, filters)}
									dateLabel={prefs.dateLabel}
									disabled={!!controlOperation || controlPending || submitting}
								/>
							{/key}
						{/if}
					</section>

					{#if data.session && posts.length}
						<section class="rail-card" aria-labelledby="reading-heading">
							<h2 class="rail-title" id="reading-heading">Your place</h2>
							{#if saved}<p class="empty-note">Place {saved.seq + 1} · epoch {saved.epoch}</p>{/if}
							<p class="empty-note">
								Save a place in up to six public scenes for this account on this device only.
							</p>
						</section>
					{/if}
					{#if data.session && !readOnly && (grants?.setCast || grants?.close)}
						<section
							class="rail-card"
							aria-labelledby="controls-heading"
							aria-busy={controlPending}
						>
							<h2 id="controls-heading" class="rail-title">Scene controls</h2>
							{#if data.session && grants.setCast}
								{#if castVersion}
									<form class="control-form" bind:this={editForm} onsubmit={saveCast}>
										{#if staleMove && !controlOperation}
											<p role="alert" class="m-field__help">
												The scene or its choices changed. Cancel this edit and review the scene.
											</p>
										{:else if canMove && (controlOperation || castVersion === scenePage.scene.cid)}
											<ScenePlacement
												fields={controlOperation ? editFields : fields}
												bind:move={moveTo}
												disabled={!!controlOperation || controlPending || submitting}
											/>
										{/if}
										<SceneCast
											actor={data.session.did}
											world={focusMode || hideTurns ? undefined : data.world.did}
											characterCast={grants.characterCast === true}
											getFilters={() => filters}
											bind:characters
											opener={scene.openedBy}
											bind:cast
											bind:this={picker}
											name={playerName}
											disabled={!!controlOperation || controlPending || submitting}
										/>
										<div class="control-actions">
											<button
												type="submit"
												class="m-button m-button--variant_filled m-button--size_sm"
												disabled={staleMove || !!controlOperation || controlPending || submitting}
												>{moveTo ? 'Save scene changes' : 'Save cast'}</button
											>
											<button
												type="button"
												class="m-button m-button--variant_text m-button--size_sm"
												onclick={cancelCastEdit}
												disabled={!!controlOperation || controlPending}>Cancel cast edit</button
											>
										</div>
									</form>
								{:else}
									<button
										bind:this={editCastButton}
										type="button"
										class="m-button m-button--variant_outline m-button--size_sm"
										onclick={() => editCast(false)}
										disabled={!!controlOperation || controlPending || submitting}>Edit cast</button
									>
									{#if canMove}
										<button
											type="button"
											class="m-button m-button--variant_outline m-button--size_sm"
											onclick={() => editCast(true)}
											disabled={!!controlOperation || controlPending || submitting}
											>Move scene</button
										>
									{/if}
								{/if}
							{/if}
							{#if grants.close}
								<div class="close-block">
									<p class="m-field__help">Closing this scene stops new posts.</p>
									<Dialog.Root
										open={closeDialogOpen}
										onOpenChange={(details) => (closeDialogOpen = details.open)}
									>
										<Dialog.Trigger
											class="m-button m-button--variant_tonal m-button--tone_danger m-button--size_sm"
											disabled={!!controlOperation || controlPending || submitting}
										>
											Close scene
										</Dialog.Trigger>
										<Dialog.Backdrop class="m-dialog__scrim" />
										<Dialog.Positioner class="dialog-pos">
											<Dialog.Content class="m-dialog__root">
												<Dialog.Title class="m-dialog__title">Close this scene?</Dialog.Title>
												<Dialog.Description class="m-dialog__body">
													Closing this scene stops new posts for everyone in the cast. Existing
													admitted posts remain readable.
												</Dialog.Description>
												<div class="m-dialog__actions">
													<Dialog.CloseTrigger class="m-button m-button--variant_text">
														Cancel
													</Dialog.CloseTrigger>
													<button
														type="button"
														class="m-button m-button--variant_filled m-button--tone_danger"
														onclick={confirmCloseScene}
													>
														Confirm close
													</button>
												</div>
											</Dialog.Content>
										</Dialog.Positioner>
									</Dialog.Root>
								</div>
							{/if}
						</section>
					{/if}
					{#if !readOnly && grants === null && data.session && scene.cast.includes(data.session.did)}
						<p class="m-field__help" role="status">
							Scene controls are unavailable. Reload to check again.
						</p>
					{/if}
					{#if controlStatus}<p class="status-note" role="status">{controlStatus}</p>{/if}
					{#if controlError}
						<div
							class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
							role="alert"
						>
							<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
							<div class="m-alert__content">
								<div class="m-alert__description">{controlError}</div>
							</div>
						</div>
						<p class="m-field__help">
							{#if controlOperation}
								Reloading does not cancel a request already sent.
							{:else}
								Reload to see the current scene before making a new change.
							{/if}
						</p>
						<div class="control-actions">
							<button
								type="button"
								class="m-button m-button--variant_outline m-button--size_sm"
								onclick={() => window.location.reload()}>Reload current scene</button
							>
							{#if controlOperation}
								<button
									type="button"
									class="m-button m-button--variant_filled m-button--size_sm"
									onclick={() => void runControl(true)}
									disabled={controlPending || hideTurns}>Retry scene change</button
								>
							{/if}
						</div>
					{/if}
				</aside>
			</div>
		{/if}
	{/snippet}
</div>

<style>
	.scene-page {
		padding-top: 8px;
	}
	.scene-heading,
	.cast-strip,
	.reading-tools {
		display: flex;
		align-items: center;
		gap: 4px;
	}
	.scene-heading {
		align-items: start;
	}
	.assignment {
		overflow-wrap: anywhere;
	}
	.scene-heading h1 {
		flex: 1;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.cast-strip {
		margin-top: 12px;
		width: fit-content;
		max-width: 100%;
		flex-wrap: wrap;
		overflow-wrap: anywhere;
		font: var(--text-ui-meta);
		color: var(--ink-muted);
		text-decoration: none;
	}
	.cast-strip .m-flag {
		max-width: 100%;
		white-space: normal;
	}
	.reading-tools {
		flex-wrap: wrap;
		margin-inline-start: -12px;
	}
	.post-place,
	#cast-heading {
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	:global(:is([data-post='card'], [data-post='dossier'], [data-post='log'])) .m-divider__root {
		display: none;
	}
	.new-line {
		display: flex;
		align-items: center;
		gap: 12px;
		color: var(--accent-ink);
		font: var(--text-ui-label);
		margin-block: 8px;
	}
	.new-line::before,
	.new-line::after {
		content: '';
		flex: 1;
		height: 1px;
		background: var(--accent);
	}
	.scene-layout {
		align-items: start;
		row-gap: 32px;
	}
	.control-form,
	.rail-card {
		min-width: 0;
		grid-template-columns: minmax(0, 1fr);
	}
	:global([data-focus='on']) .m-world__sceneFields .m-lanes__root {
		display: flex;
	}
	.account {
		min-width: 0;
		font: 500 13px/1.5 var(--font-ui);
		overflow-wrap: anywhere;
	}
	.account summary {
		cursor: pointer;
		color: var(--ink);
	}
	.account > a {
		color: var(--ink-muted);
		user-select: all;
	}
	.compose-section {
		display: contents;
	}
	.posts-section {
		margin-bottom: 20px;
	}
	.anon-box {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
		padding: 16px;
		background-color: var(--surface-quiet);
		border-radius: var(--radius-md);
	}
	.scene-rail {
		display: grid;
		gap: 16px;
		min-width: 0;
	}
	@media (max-width: 1059px) {
		.m-world__railLanes {
			display: none;
		}
	}
	@media (min-width: 1060px) {
		.cast-strip {
			display: none;
		}
		.scene-rail {
			max-height: calc(100dvh - var(--chrome-offset, 72px) - 24px);
			overflow: auto;
			padding-inline: 4px;

			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
	:global([data-focus='on']) .scene-rail {
		display: none;
	}
	.rail-card {
		display: grid;
		gap: 10px;
		padding: 4px;
	}
	.rail-title {
		margin: 0;
		font: 600 14px/20px var(--font-ui);
		color: var(--ink);
	}
	.cast-list {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: 6px;
		font-size: 13px;
		line-height: 18px;
		color: var(--ink-muted);
	}
	.cast-names {
		display: grid;
		gap: 2px;
	}
	.cast-names a {
		font-weight: 600;
		color: var(--accent-ink);
	}
	.cast-member {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: 4px 8px;
		overflow-wrap: anywhere;
	}
	.control-form {
		display: grid;
		gap: 10px;
	}
	.control-actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.close-block {
		display: grid;
		gap: 8px;
		padding-top: 12px;
		border-top: 1px solid var(--line);
	}
	.empty-note,
	.status-note {
		margin: 0;
		font-size: 13.5px;
		line-height: 1.5;
		color: var(--ink-muted);
	}
	.more-wrap {
		display: flex;
		justify-content: flex-start;
	}
	.state-card {
		display: grid;
		gap: 14px;
		max-width: 560px;
		padding: 24px 0;
	}
	.state-card h1 {
		margin: 0;
		font: 600 26px/32px var(--font-ui);
	}
	:global(.dialog-pos) {
		position: fixed;
		inset: 0;
		z-index: 81;
		display: grid;
		place-items: center;
		padding: 16px;
	}
</style>
