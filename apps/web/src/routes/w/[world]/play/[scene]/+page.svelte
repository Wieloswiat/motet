<script lang="ts">
	import DeletePost from '#lib/components/DeletePost.svelte';
	import ProsePreview from '#lib/components/ProsePreview.svelte';
	import { Dialog } from '@ark-ui/svelte/dialog';
	import { resolve } from '$app/paths';
	import { onMount, tick, untrack } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import {
		at_motet_pilot_createpost,
		at_motet_pilot_post,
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
	import { world } from '#lib/motet/world.js';
	import { cursorBefore, readPlaces, setPlace, type Place } from '../reading.js';
	import { decodePost, decodeScene } from '../records.js';
	import WorldRoll from '#lib/components/WorldRoll.svelte';
	import LaneFilter from '#lib/member-play/LaneFilter.svelte';
	import { playerLabels } from '#lib/components/players.js';
	import CastPicker from '#lib/member-play/CastPicker.svelte';
	import PublicComposer from './PublicComposer.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldParam = $derived(encodeURIComponent(data.world.did));
	const pageRef = { world: 'motet' };

	let scenePage = $state<at_motet_pilot_getscene.GetSceneOutput | null>(
		untrack(() => data.scenePage)
	);

	let posts = $state<at_motet_pilot_querydefs.AdmittedPost[]>(
		untrack(() => data.scenePage?.posts ?? [])
	);

	let cursor = $state<string | undefined>(untrack(() => data.scenePage?.cursor));
	let scene = $derived(scenePage ? decodeScene(scenePage.scene, data.world.did) : null);
	let saved = $state<Place>();
	let saveFailed = $state<Place>();
	let sceneLoading = $state(false);
	let sceneError = $state('');
	let moreLoading = $state(false);
	let moreError = $state('');
	let composer = $state<PublicComposer>();
	let laneFilter = $state<'both' | 'ic' | 'ooc'>('both');
	let focusMode = $state(false);
	let closeDialogOpen = $state(false);
	let submitting = $state(false);
	let postStatus = $state('');
	let sceneController: AbortController | null = null;
	let postController: AbortController | null = null;
	let moreController: AbortController | null = null;
	let controlController: AbortController | null = null;
	let castVersion = $state<string>();
	let cast = $state<string[]>([]);
	let picker = $state<CastPicker>();
	let editForm = $state<HTMLFormElement>();
	let editCastButton = $state<HTMLButtonElement | null>(null);
	let controlPending = $state(false);
	let controlError = $state('');
	let controlStatus = $state('');
	let closeAcknowledged = $state(false);
	let closed = $derived(scene?.state === 'closed' || closeAcknowledged);

	let controlOperation = $state<
		| { kind: 'cast'; input: at_motet_pilot_setscenecast.SetSceneCastInput; cid?: string }
		| { kind: 'close'; input: at_motet_pilot_closescene.CloseSceneInput; cid?: string }
		| undefined
	>();

	const pollBudget = 20_000;
	const pollInterval = 1_000;

	onMount(() => {
		focusMode = getPreferences().focus;
		recordRecentWorld(
			data.world.handle ?? data.world.did,
			data.world.displayName ?? data.world.handle ?? data.world.did
		);

		return subscribePreferences((prefs) => {
			focusMode = prefs.focus;
		});
	});

	$effect(() => {
		const initialPage = data.scenePage;
		const actor = data.world.did;
		const sceneKey = data.sceneKey;
		saved = data.session
			? readPlaces(data.session.did).find(
					(entry) => entry.world === actor && entry.scene === sceneKey
				)
			: undefined;
		saveFailed = undefined;
		laneFilter = 'both';
		scenePage = initialPage;
		posts = initialPage?.posts ?? [];
		cursor = initialPage?.cursor;
		sceneError = '';
		moreError = '';
		postStatus = '';
		submitting = false;
		moreLoading = false;
		castVersion = undefined;
		cast = [];
		controlPending = false;
		controlError = '';
		controlStatus = '';
		controlOperation = undefined;
		closeAcknowledged = false;
		closeDialogOpen = false;

		if (!initialPage) startScenePoll(actor, sceneKey);

		return () => {
			sceneController?.abort();
			postController?.abort();
			moreController?.abort();
			controlController?.abort();
		};
	});

	function atPlace(mark: Place | undefined, place: Place): boolean {
		return mark?.epoch === place.epoch && mark.seq === place.seq;
	}

	function togglePlace(place: Place): void {
		if (!data.session) return;
		const next = atPlace(saved, place) ? null : place;

		if (!setPlace(data.session.did, data.world.did, data.sceneKey, next)) {
			saveFailed = place;

			return;
		}

		saveFailed = undefined;
		saved = next ?? undefined;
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

	function getPage(
		actor: string,
		sceneKey: string,
		pageCursor: string | undefined,
		signal: AbortSignal,
		deadline: number
	): Promise<at_motet_pilot_getscene.GetSceneOutput> {
		const boundedFetch: typeof fetch = (input, init) =>
			fetch(input, {
				...init,
				signal: AbortSignal.any([signal, AbortSignal.timeout(Math.max(1, deadline - Date.now()))])
			});

		return query<at_motet_pilot_getscene.GetSceneOutput>(
			boundedFetch,
			at_motet_pilot_getscene.GetSceneNsid,
			{ actor, scene: sceneKey, limit: 100, cursor: pageCursor ?? cursorBefore(data.from) }
		);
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

	async function waitForPost(
		actor: string,
		sceneKey: string,
		uri: string,
		cid: string,
		admitted: boolean,
		onadmitted: () => void,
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
						postStatus = `Refused: ${status.reason ?? 'No reason was provided.'}`;

						return;
					}

					if (status.status === 'failed') {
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

	const timestamp = new Intl.DateTimeFormat('en', {
		dateStyle: 'medium',
		timeStyle: 'short',
		timeZone: 'UTC'
	});

	function dateLabel(value: string): string {
		const date = Date.parse(value);

		return Number.isFinite(date) ? `${timestamp.format(date)} UTC` : value;
	}

	function editCast(): void {
		if (!scene || !scenePage) return;
		// Posting can refresh the scene while the editor still shows the previous cast.
		castVersion = scenePage.scene.cid;
		cast = [...new Set(scene.cast)];
		void tick().then(() => editForm?.querySelector('input')?.focus());
	}

	function cancelCastEdit(): void {
		castVersion = undefined;
		void tick().then(() => editCastButton?.focus());
	}

	function saveCast(event: SubmitEvent): void {
		event.preventDefault();

		if (
			!castVersion ||
			!data.sceneControls?.setCast ||
			controlOperation ||
			controlPending ||
			!picker?.includePlayer()
		)
			return;
		controlOperation = {
			kind: 'cast',
			input: {
				world: data.world.did,
				scene: data.sceneKey,
				op: crypto.randomUUID(),
				swapRecord: castVersion,
				cast: [...cast]
			}
		};
		void runControl();
	}

	function confirmCloseScene(): void {
		closeDialogOpen = false;

		if (
			composer?.hasText() &&
			!window.confirm('Closing the scene will remove the text in your editor. Close anyway?')
		)
			return;

		if (!scenePage || !data.sceneControls?.close || closed || controlOperation || controlPending)
			return;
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
			AbortSignal.any([signal, AbortSignal.timeout(pollBudget)])
		);
	}

	async function runControl(): Promise<void> {
		const operation = controlOperation;

		if (!operation || controlPending) return;
		controlController?.abort();
		const controller = new AbortController();
		controlController = controller;
		controlPending = true;
		controlError = '';
		controlStatus = operation.cid
			? 'Waiting for the scene update to appear…'
			: 'Saving scene changes…';

		try {
			if (!operation.cid) {
				const result = await saveControl(
					operation.kind === 'cast'
						? at_motet_pilot_setscenecast.SetSceneCastNsid
						: at_motet_pilot_closescene.CloseSceneNsid,
					operation.input,
					controller.signal
				);

				if (controller.signal.aborted) return;
				operation.cid = result.cid;

				if (operation.kind === 'close') closeAcknowledged = true;
			}

			controlStatus = 'Saved. Waiting for the scene update to appear…';
			const deadline = Date.now() + pollBudget;

			while (!controller.signal.aborted && Date.now() < deadline) {
				const result = await getPage(
					operation.input.world,
					operation.input.scene,
					undefined,
					controller.signal,
					deadline
				);

				if (controller.signal.aborted) return;

				if (result.scene.cid === operation.cid) {
					scenePage = result;
					posts = result.posts;
					cursor = result.cursor;
					controlOperation = undefined;
					castVersion = undefined;
					controlStatus = operation.kind === 'close' ? 'Scene closed.' : 'Cast updated.';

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
				const detail = cause instanceof Error ? cause.message : 'Could not update this scene.';
				controlError = `${detail} ${operation.cid ? 'Retry checking the saved update.' : 'Retry sends the same scene change, not a new operation.'}`;
			}
		} finally {
			if (!controller.signal.aborted) controlPending = false;
		}
	}

	async function createPost(
		draft: at_motet_pilot_createpost.CreatePostInput,
		onadmitted: () => void
	): Promise<void> {
		if (
			!data.session ||
			draft.author !== data.session.did ||
			draft.world !== data.world.did ||
			draft.scene !== data.sceneKey ||
			!scene?.cast.includes(draft.author) ||
			closed ||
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
			>(at_motet_pilot_createpost.CreatePostNsid, draft);

			if (controller.signal.aborted) return;

			if (result.status === 'refused') {
				postStatus = `Refused: ${result.reason ?? 'No reason was provided.'}`;

				return;
			}

			if (result.status === 'failed') {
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

			if (result.status === 'admitted') onadmitted();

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
				onadmitted,
				controller.signal
			);
		} catch (cause) {
			if (!controller.signal.aborted)
				postStatus =
					cause instanceof Error ? `Could not post: ${cause.message}` : 'Could not post.';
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
		<bdi>{did}</bdi>
	</details>
{/snippet}

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page scene-page" id="main-content" tabindex="-1">
		<nav class="scene-nav" aria-label="Scene navigation">
			<a
				class="m-button m-button--variant_text m-button--size_sm back-link"
				href={resolve('/w/[world]/play', { world: worldParam })}>Back to scenes</a
			>
			{#if scene}
				<div class="scene-tools">
					{#if posts.length > 1}
						<a class="m-button m-button--variant_text m-button--size_sm" href="#latest-post">
							{cursor ? 'Jump to last loaded post' : 'Jump to latest'}
						</a>
					{/if}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						aria-pressed={focusMode}
						onclick={toggleFocusMode}
					>
						{focusMode ? 'Exit focus' : 'Focus'}
					</button>
				</div>
			{/if}
		</nav>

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
				<p class="world-crumb">
					Public · {data.world.displayName ?? data.world.handle ?? data.world.did}
				</p>
				<h1 class="m-world__sceneTitle" style="overflow-wrap:anywhere">{scene.title}</h1>
				<div class="m-world__sceneFields">
					<span class="m-chip m-chip--kind_fact">{scene.state}</span>
					<LaneFilter bind:lane={laneFilter} />
				</div>
				{#if data.from || (data.session && posts.length)}
					<div class="reading-tools">
						{#if data.from}
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve('/w/[world]/play/[scene]', {
									world: worldParam,
									scene: encodeURIComponent(scene.key)
								})}>From the beginning</a
							>
						{/if}
						{#if data.session && saved && !atPlace(data.from, saved)}
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve(`/w/[world]/play/[scene]?from=${saved.epoch}:${saved.seq}`, {
									world: worldParam,
									scene: encodeURIComponent(scene.key)
								})}>Resume at place {saved.seq + 1} · epoch {saved.epoch}</a
							>
						{/if}
						{#if data.session && posts.length}
							<p class="empty-note">
								Save a place in up to six public scenes for this account on this device only.
							</p>
						{/if}
					</div>
				{/if}
			</header>

			<div class="m-world__layout scene-layout">
				<div class="m-world__stream scene-stream" data-show={laneFilter}>
					<section aria-labelledby="posts-heading" class="posts-section">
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
						{#each posts as post, index (`${post.uri}:${post.cid}:${index}`)}
							{@const content = decodePost(post)}
							{@const isOoc = content?.register === 'out-of-character'}
							<article
								id={index === posts.length - 1 ? 'latest-post' : undefined}
								class={`m-post__root ${isOoc ? 'm-post__root--lane_ooc' : 'm-post__root--lane_ic'} admitted-post`}
								aria-label={`Post by ${playerName(post.author)}`}
							>
								<header class="post-head">
									<div class="post-identity">
										{#if post.characterName && content?.characterKey}
											<a
												class="post-author"
												href={resolve('/characters/public/[author]/[rkey]', {
													author: encodeURIComponent(post.author),
													rkey: content.characterKey
												})}><bdi>{post.characterName}</bdi></a
											>
										{:else if post.authorName}
											<strong class="post-author"><bdi>{post.authorName}</bdi></strong>
										{/if}
										{@render identity(post.author)}
										{#if content}
											<span class="post-register">
												{content.register === 'out-of-character'
													? 'Out of character'
													: content.register === 'in-character'
														? 'In character'
														: content.register}
											</span>
										{/if}
									</div>
									<div class="post-meta">
										<span>Place {post.place.seq + 1}</span>
										{#if post.place.epoch > 0}<span>Epoch {post.place.epoch}</span>{/if}
										{#if content}
											<time datetime={content.createdAt}>{dateLabel(content.createdAt)}</time>
										{/if}
									</div>
								</header>
								{#if content}
									<pre
										class={isOoc
											? 'm-prose m-prose--ui post-body'
											: 'm-prose post-body'}>{content.body}</pre>
									{#if content.roll}<WorldRoll roll={content.roll} />{/if}
									{#if data.session}
										<ProsePreview source={content.body} createdAt={content.createdAt} />
									{/if}
								{:else}
									<p class="empty-note">
										This admitted post cannot be displayed because its record is invalid.
									</p>
								{/if}
								{#if data.session && content}
									{@const marked = atPlace(saved, post.place)}
									<div class="post-actions">
										<button
											class="m-button m-button--variant_text m-button--size_sm"
											type="button"
											aria-pressed={marked}
											onclick={() => togglePlace(post.place)}
										>
											<span class="m-icon" aria-hidden="true"
												>{marked ? 'bookmark_added' : 'bookmark_add'}</span
											>
											{marked ? 'Place saved' : 'Save place'}
										</button>
										{#if data.session.did === post.author}<DeletePost {post} />{/if}
									</div>
									{#if atPlace(saveFailed, post.place)}<p role="alert" class="status-note">
											Could not update your saved place on this device.
										</p>{/if}
								{/if}
							</article>
						{/each}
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

					<section aria-labelledby="compose-heading" class="compose-section">
						<h2 id="compose-heading" class="section-label">Write a post</h2>
						{#if closed}
							<p class="empty-note" role="status">
								This scene is closed. New posts are not accepted.
							</p>
						{/if}
						{#if !closed && controlOperation?.kind === 'close'}
							<p class="empty-note" role="status">
								A close request is unresolved. Retry the scene change before posting.
							</p>
						{:else if data.session}
							{#if !closed && !scene.cast.includes(data.session.did)}
								<p class="empty-note">Only cast members can post. Ask the owner to add you.</p>
							{/if}
							{#key JSON.stringify([data.session.did, data.world.did, data.sceneKey])}
								<PublicComposer
									bind:this={composer}
									closed={closed || !scene.cast.includes(data.session.did)}
									author={data.session.did}
									world={data.world.did}
									scene={data.sceneKey}
									blocked={submitting || moreLoading || controlPending}
									onpost={createPost}
								/>
							{/key}
						{:else if !closed}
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
					<section class="m-page__panel rail-card" aria-labelledby="cast-heading">
						<h2 id="cast-heading" class="rail-title">Cast</h2>
						<ul class="cast-list">
							{#each scene.cast as member, index (`${member}:${index}`)}
								<li class="cast-member">
									{@render identity(member)}{#if member === scene.openedBy}<span>Opener</span>{/if}
								</li>
							{/each}
						</ul>
					</section>

					{#if !closed && (data.sceneControls?.setCast || data.sceneControls?.close)}
						<section
							class="m-page__panel rail-card"
							aria-labelledby="controls-heading"
							aria-busy={controlPending}
						>
							<h2 id="controls-heading" class="rail-title">Scene controls</h2>
							{#if data.session && data.sceneControls.setCast}
								{#if castVersion}
									<form class="control-form" bind:this={editForm} onsubmit={saveCast}>
										<CastPicker
											actor={data.session.did}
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
												disabled={!!controlOperation || controlPending || submitting}
												>Save cast</button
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
										onclick={editCast}
										disabled={!!controlOperation || controlPending || submitting}>Edit cast</button
									>
								{/if}
							{/if}
							{#if data.sceneControls.close}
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
					{#if !closed && data.sceneControlsUnavailable && data.session && scene.cast.includes(data.session.did)}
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
							Reload to check the current scene before starting a different change. Reloading does
							not cancel a request already sent.
						</p>
						<div class="control-actions">
							<button
								type="button"
								class="m-button m-button--variant_outline m-button--size_sm"
								onclick={() => window.location.reload()}>Reload current scene</button
							>
							<button
								type="button"
								class="m-button m-button--variant_filled m-button--size_sm"
								onclick={() => void runControl()}
								disabled={controlPending}>Retry scene change</button
							>
						</div>
					{/if}
				</aside>
			</div>
		{/if}
	</main>
</div>

<style>
	.scene-page {
		padding-top: 20px;
	}
	.scene-nav {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}
	.back-link {
		margin-inline-start: -12px;
	}
	.scene-tools {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px;
	}
	.scene-header {
		padding-block: 16px 20px;
		border-bottom: 1px solid var(--line);
		margin-bottom: 24px;
	}
	.world-crumb {
		margin: 0 0 6px;
		font-size: 13px;
		color: var(--ink-muted);
		overflow-wrap: anywhere;
	}
	.reading-tools {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px 12px;
		margin-block-start: 12px;
	}
	.post-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 8px;
	}
	.scene-layout {
		align-items: start;
		row-gap: 32px;
	}
	.scene-stream,
	.posts-section,
	.admitted-post,
	.compose-section,
	.scene-tools,
	.control-form,
	.rail-card {
		min-width: 0;
		grid-template-columns: minmax(0, 1fr);
	}
	.posts-section {
		display: grid;
		gap: var(--post-gap, 28px);
	}
	.admitted-post {
		gap: 10px;
		padding-block: 16px;
		border-top: 1px solid var(--line);
	}
	.admitted-post:first-of-type {
		border-top: 0;
		padding-top: 0;
	}
	.m-post__root--lane_ooc.admitted-post {
		padding: 16px 18px;
		border-top: 0;
		border-radius: var(--radius-md);
		background-color: var(--surface-quiet);
	}
	.post-head {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		justify-content: space-between;
		gap: 4px 16px;
	}
	.post-identity {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 4px 10px;
		min-width: 0;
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
	.account > bdi {
		color: var(--ink-muted);
		user-select: all;
	}
	.post-author {
		font-family: var(--font-ui);
		font-size: 14px;
		font-weight: 600;
		color: var(--ink);
		overflow-wrap: anywhere;
	}
	.post-register {
		font-size: 12.5px;
		color: var(--ink-muted);
	}
	.post-meta {
		display: flex;
		flex-wrap: wrap;
		gap: 4px 12px;
		font-size: 12.5px;
		color: var(--ink-muted);
		font-variant-numeric: tabular-nums;
	}
	.post-body {
		margin: 0;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	.compose-section {
		margin-top: 32px;
		display: grid;
		gap: 12px;
	}
	.section-label {
		margin: 0;
		font: 600 15px/20px var(--font-ui);
		color: var(--ink);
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
	@media (min-width: 1060px) {
		.scene-rail {
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
	:global([data-focus='on']) .scene-rail {
		display: none;
	}
	.rail-card {
		gap: 12px;
		padding: 16px;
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
	.cast-member {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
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
