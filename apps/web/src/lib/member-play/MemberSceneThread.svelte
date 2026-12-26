<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { playerLabels } from '#lib/components/players.js';
	import WorldRoll from '#lib/components/WorldRoll.svelte';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import LaneFilter from './LaneFilter.svelte';
	import type { MemberScenePage, Place } from './api.js';

	let lane = $state<'ic' | 'ooc' | 'both'>('both');

	let {
		actor,
		scene,
		laterPage,
		busy,
		onback,
		onpage
	}: {
		actor: string;
		scene: MemberScenePage;
		laterPage: boolean;
		busy: boolean;
		onback: () => void;
		onpage: (after?: Place) => Promise<void>;
	} = $props();

	const prefs = localPreferences();
	let handles = $state.raw<Map<string, string>>();

	$effect(() => {
		const request = new AbortController();
		const authors = scene.places.flatMap((entry) => (entry.kind === 'post' ? [entry.author] : []));
		handles = undefined;
		void playerLabels(actor, authors, request.signal).then((labels) => {
			if (!request.signal.aborted) handles = labels;
		});

		return () => request.abort();
	});
</script>

<nav aria-label="Scene navigation">
	<button class="m-button m-button--variant_text" type="button" onclick={onback} disabled={busy}
		>Back to scenes</button
	>
</nav>
<header class="m-world__sceneHeader">
	<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>{scene.title}</h1>
	<div class="m-world__sceneFields">
		<span class="m-meta"
			><span class="m-icon" aria-hidden="true">lock</span>Members only{scene.archived
				? ' · World archived · read only'
				: ''}</span
		>
		{#if scene.places.length}<LaneFilter bind:lane />{/if}
	</div>
</header>
<div class="m-world__stream">
	<section aria-labelledby="member-posts" class="posts-section">
		<h2 class="m-visually-hidden" id="member-posts">Admitted posts</h2>
		{#if scene.places.length === 0}
			<p>{laterPage ? 'No posts on this page.' : 'No posts have been admitted yet.'}</p>
		{:else}
			<SafetyReader {actor} page={scene}>
				{#each scene.places as entry (`${entry.place.epoch}:${entry.place.seq}`)}
					{#if entry.kind === 'post'}
						{@const ooc = entry.register === 'out-of-character'}
						{@const handle = handles?.get(entry.author)}
						{@const role = scene.memberRoles?.find((item) => item.id === entry.memberCharacter)}
						<div class="place" hidden={lane !== 'both' && ooc !== (lane === 'ooc')}>
							<SafePost
								author={entry.author}
								text={`${role?.name ?? ''} ${handle ?? ''} ${entry.body}`}
							>
								<article
									class={`m-post__root ${ooc ? 'm-post__root--lane_ooc' : 'm-post__root--lane_ic'} admitted-post`}
								>
									<header class="post-register">
										{#if role}<strong><bdi>{role.name}</bdi></strong>{/if}
										<details>
											<summary
												><bdi>{handle ? `@${handle}` : `Player …${entry.author.slice(-6)}`}</bdi
												></summary
											>
											<bdi>{entry.author}</bdi>
										</details>
										<span
											>Place {entry.place.seq + 1} · {ooc
												? 'Out of character'
												: 'In character'}</span
										>
										{#if entry.createdAt}
											<time datetime={entry.createdAt}>{prefs.dateLabel(entry.createdAt)}</time>
										{/if}
									</header>
									<pre
										class={ooc
											? 'm-prose m-prose--ui post-body'
											: 'm-prose post-body'}>{entry.body}</pre>
									{#if entry.roll}<WorldRoll roll={entry.roll} />{/if}
								</article>
							</SafePost>
						</div>
					{:else}
						<p class="unavailable-post">Post unavailable.</p>
					{/if}
				{/each}
			</SafetyReader>
		{/if}
		{#if scene.next !== undefined || laterPage}
			<div class="pages">
				{#if laterPage}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => onpage()}
						disabled={busy}>First page</button
					>
				{/if}
				{#if scene.next !== undefined}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => onpage(scene.next)}
						disabled={busy}>Next page</button
					>
				{/if}
			</div>
		{/if}
	</section>
</div>

<style>
	.m-world__sceneHeader {
		width: 100%;
		min-width: 0;
		border-bottom: 1px solid var(--line);
		padding-bottom: 16px;
	}
	.m-world__sceneFields {
		flex-wrap: wrap;
		gap: 8px;
	}
	.posts-section,
	.admitted-post {
		grid-template-columns: minmax(0, 1fr);
	}
	.posts-section {
		display: grid;
		gap: var(--post-gap, 28px);
	}
	.place:empty {
		display: none;
	}
	.admitted-post {
		gap: 10px;
		padding-block: 16px;
		border-top: 1px solid var(--line);
	}
	.place:first-of-type > .admitted-post {
		border-top: 0;
		padding-top: 0;
	}
	.m-post__root--lane_ooc.admitted-post {
		padding: 16px 18px;
		border-top: 0;
		border-radius: var(--radius-md);
		background: var(--surface-quiet);
	}
	.post-register,
	.unavailable-post {
		font-size: 13px;
		color: var(--ink-muted);
	}
	.post-register {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 4px 16px;
	}
	strong {
		font: 600 17px/24px var(--font-ui);
		color: var(--ink);
		overflow-wrap: anywhere;
	}
	details {
		min-width: 0;
		overflow-wrap: anywhere;
	}
	summary {
		cursor: pointer;
		color: var(--ink);
		font-weight: 600;
	}
	details > bdi {
		user-select: all;
	}
	.post-body {
		margin: 0;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	.pages {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
</style>
