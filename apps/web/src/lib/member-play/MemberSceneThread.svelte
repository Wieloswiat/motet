<script lang="ts">
	import type { MemberScenePage, Place } from './api.js';

	let {
		scene,
		laterPage,
		busy,
		onback,
		onpage
	}: {
		scene: MemberScenePage;
		laterPage: boolean;
		busy: boolean;
		onback: () => void;
		onpage: (after?: Place) => Promise<void>;
	} = $props();
</script>

<nav aria-label="Scene navigation">
	<button class="m-button m-button--variant_text" type="button" onclick={onback} disabled={busy}
		>Back to scenes</button
	>
</nav>
<header class="m-world__sceneHeader">
	<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>{scene.title}</h1>
</header>
<div class="m-world__stream">
	<section aria-labelledby="member-posts" class="posts-section">
		<h2 class="m-visually-hidden" id="member-posts">Admitted posts</h2>
		{#if scene.places.length === 0}
			<p>{laterPage ? 'No posts on this page.' : 'No posts have been admitted yet.'}</p>
		{/if}
		{#each scene.places as entry (`${entry.place.epoch}:${entry.place.seq}`)}
			{#if entry.kind === 'post'}
				{@const ooc = entry.register === 'out-of-character'}
				<article
					class={`m-post__root ${ooc ? 'm-post__root--lane_ooc' : 'm-post__root--lane_ic'} admitted-post`}
				>
					<header class="post-register">{ooc ? 'Out of character' : 'In character'}</header>
					<pre
						class={ooc ? 'm-prose m-prose--ui post-body' : 'm-prose post-body'}>{entry.body}</pre>
				</article>
			{:else}
				<p class="unavailable-post">Post unavailable.</p>
			{/if}
		{/each}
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
	.posts-section {
		display: grid;
		gap: var(--post-gap, 28px);
	}
	.admitted-post {
		display: grid;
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
		background: var(--surface-quiet);
	}
	.post-register,
	.unavailable-post {
		font-size: 13px;
		color: var(--ink-muted);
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
