<script module lang="ts">
	import { plainText } from '#lib/links/inline.js';

	// A name from another player can contain Typst code, even in a malformed link.
	export function hasLinkSyntax(body: string) {
		return body.includes('](/');
	}

	export function postParts(body: string, register: string) {
		if (register === 'out-of-character') return [body];

		// Bound the number of rich blocks. Keep the remaining lines in one pre-wrapped paragraph.
		const limit = 64;
		const parts = body.split(/(\r?\n(?:[ \t]*\r?\n)+)/, limit);

		if (parts.length === limit) parts.push(body.slice(parts.join('').length));

		return parts;
	}

	export function postText(body: string, register: string) {
		return postParts(body, register)
			.map((part, index) => (index % 2 ? part : plainText(part)))
			.join('');
	}
</script>

<script lang="ts">
	import { resolve } from '$app/paths';
	import type { Snippet } from 'svelte';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import AccountSafety from '#lib/moderation/AccountSafety.svelte';
	import type { ReportTarget } from '#lib/moderation/api.js';
	import ReportDialog from '#lib/moderation/ReportDialog.svelte';
	import DeletePost from '#lib/components/DeletePost.svelte';
	import ProsePreview from '#lib/components/ProsePreview.svelte';
	import WorldRoll from '#lib/components/WorldRoll.svelte';
	import Inline from '#lib/links/Inline.svelte';
	import type { PostView } from '../records.js';
	import type { Place } from '../reading.js';
	import Actions from './Actions.svelte';

	let {
		post,
		content,
		actor,
		identity,
		author,
		path,
		parent,
		target,
		date,
		marked,
		failed,
		save,
		onreport,
		sources,
		reply
	}: {
		post: defs.AdmittedPost;
		sources?: WeakMap<Element, string>;
		content: PostView;
		actor?: string;
		identity: Snippet<[string]>;
		author: string;
		path: string;
		parent?: Place;
		target: { world: string; scene: string };
		date: string;
		marked: boolean;
		failed: boolean;
		save: (unread: boolean) => void;
		onreport?: (target: ReportTarget) => void;
		reply?: (quote: boolean) => void;
	} = $props();

	const lane = $derived(content.register === 'out-of-character' ? 'ooc' : 'ic');

	const speaker = $derived(
		content.characterKey ? post.characterName || 'Unavailable character' : post.authorName || author
	);

	const views = ['source', 'record'] as const;
	let record: HTMLDialogElement;
	let viewed = $state<'source' | 'record'>();
	const dialogTitle = $derived(viewed === 'source' ? 'Post source' : 'Public post record');
</script>

{#snippet avatar(small: boolean)}
	<span
		class="m-avatar m-avatar--kind_{lane === 'ooc' ? 'account' : 'character'} m-avatar--size_{small
			? 'sm'
			: lane === 'ooc'
				? 'md'
				: 'lg'}"
		aria-hidden="true">{Array.from(speaker.replace(/^@/, ''))[0]?.toUpperCase()}</span
	>
{/snippet}

{#snippet answer(quote: boolean, close?: () => void)}
	{@const label = quote ? 'Quote' : 'Reply'}
	<button
		class={close
			? 'm-menu__item'
			: 'm-icon-button m-icon-button--variant_standard m-icon-button--size_sm'}
		type="button"
		title={label}
		aria-label={label}
		onclick={() => {
			close?.();
			reply?.(quote);
		}}
	>
		<span class="m-icon" aria-hidden="true">{quote ? 'format_quote' : 'reply'}</span
		>{#if close}{label}{/if}
	</button>
{/snippet}

<article
	{@attach (node) => {
		sources?.set(node, content.body);
	}}
	class="m-post__root m-post__root--lane_{lane} m-marked"
	aria-label={content.characterKey ? `Post by ${author} as ${speaker}` : `Post by ${author}`}
>
	<div class="m-post__portrait m-post__portrait--lane_{lane}">{@render avatar(false)}</div>
	<div class="m-post__main">
		<header class="m-post__header m-post__header--lane_{lane}">
			<div class="m-post__mini m-post__mini--lane_{lane}">{@render avatar(true)}</div>
			<div class="m-post__speaker">
				{#if post.characterName && content.characterKey}
					<a
						class="m-post__name m-post__name--lane_{lane}"
						href={resolve('/w/[world]/characters/[author]/[rkey]', {
							world: target.world,
							author: encodeURIComponent(post.author),
							rkey: encodeURIComponent(content.characterKey)
						})}><bdi>{post.characterName}</bdi></a
					>
				{:else if content.characterKey}
					<span class="m-post__name m-post__name--lane_{lane}">{speaker}</span>
				{:else if post.authorName}
					<a
						class="m-post__name m-post__name--lane_{lane}"
						href={resolve('/profile/[author]', { author: encodeURIComponent(post.author) })}
						><bdi>{post.authorName}</bdi></a
					>
				{:else}
					<div class="m-post__name m-post__name--lane_{lane}">{@render identity(post.author)}</div>
				{/if}
			</div>
			<div class="m-post__author">
				<span class="m-icon" aria-hidden="true">{lane === 'ic' ? 'edit_note' : 'chat'}</span>
				{#if content.characterKey && post.authorName}
					<a href={resolve('/profile/[author]', { author: encodeURIComponent(post.author) })}
						><bdi>{post.authorName}</bdi></a
					>
				{/if}
				{#if post.authorName || content.characterKey}{@render identity(post.author)}{/if}
				<span>Place {post.place.seq + 1}</span>
				{#if post.place.epoch > 0}<span>Epoch {post.place.epoch}</span>{/if}
				<span>{lane === 'ic' ? 'In character' : 'Out of character'}</span>
			</div>
			<div class="m-post__meta">
				<time datetime={content.createdAt}>{date}</time>
				{#if reply}<span class="quick">{@render answer(false)}{@render answer(true)}</span>{/if}
				<Actions label="Post actions" {path}>
					{#snippet children(close)}
						{#if reply}{@render answer(false, close)}{@render answer(true, close)}{/if}
						{#if actor}
							<button
								type="button"
								class="m-menu__item"
								onclick={() => {
									save(true);
									close();
								}}
								><span class="m-icon" aria-hidden="true">mark_chat_unread</span>Mark unread from
								here</button
							>
							<p class="m-field__help">Moves your saved place on this device.</p>
						{/if}
						{#each views as view (view)}
							<button
								type="button"
								class="m-menu__item"
								onclick={() => {
									close();
									viewed = view;
									record.showModal();
								}}
								><span class="m-icon" aria-hidden="true"
									>{view === 'source' ? 'notes' : 'data_object'}</span
								>View {view}</button
							>
						{/each}
					{/snippet}
				</Actions>
			</div>
		</header>
		{#if parent}<a
				class="m-post__follows"
				href={resolve(`/w/[world]/play/[scene]?from=${parent.epoch}:${parent.seq}`, target)}
				><span class="m-icon" aria-hidden="true">reply</span>In reply to place {parent.seq + 1} · epoch
				{parent.epoch}</a
			>{/if}
		{#if lane === 'ooc'}
			<pre dir="auto" class="m-post__body m-post__body--lane_ooc m-prose m-prose--ui"><Inline
					text={content.body}
					rich
				/></pre>
		{:else}
			<div
				class="m-post__body m-post__body--lane_ic m-prose"
				class:m-prose--lead={post.place.seq === 0}
			>
				{#each postParts(content.body, content.register) as part, index (index)}{#if index % 2}{part}{:else if part}<p
							dir="auto"
						>
							<Inline text={part} rich />
						</p>{/if}{/each}
			</div>
		{/if}
		{#if content.roll}<WorldRoll roll={content.roll} />{/if}
		{#if actor}
			<div class="m-post__actions m-post__actions--lane_{lane}">
				{#if !hasLinkSyntax(content.body)}
					<ProsePreview source={content.body} createdAt={content.createdAt} />
				{/if}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					aria-pressed={marked}
					onclick={() => save(false)}
				>
					<span class="m-icon" aria-hidden="true">{marked ? 'bookmark_added' : 'bookmark_add'}</span
					>{marked ? 'Place saved' : 'Save place'}
				</button>
				{#if actor === post.author}<DeletePost {post} />{:else}
					<ReportDialog
						{actor}
						{onreport}
						subject={post.author}
						handle={post.authorHandle}
						post={{ uri: post.uri, cid: post.cid, excerpt: content.body.slice(0, 200) }}
					/>
					<AccountSafety {actor} subject={post.author} />
				{/if}
			</div>
			{#if failed}<p role="alert" class="m-field__help">
					Could not update your saved place on this device.
				</p>{/if}
		{/if}
	</div>
	<dialog
		bind:this={record}
		class="m-dialog__root"
		aria-label={dialogTitle}
		onclose={() => (viewed = undefined)}
	>
		<h2 class="m-dialog__title">{dialogTitle}</h2>
		{#if viewed === 'source'}<pre class="m-dialog__body" dir="auto">{content.body}</pre>
		{:else if viewed === 'record'}<pre class="m-dialog__body">{JSON.stringify(
					{ uri: post.uri, cid: post.cid, value: post.value },
					null,
					2
				)}</pre>{/if}
		<div class="m-dialog__actions">
			<button class="m-button m-button--variant_text" type="button" onclick={() => record.close()}
				>Close</button
			>
		</div>
	</dialog>
</article>

<style>
	pre,
	.m-post__body p {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	.m-post__body {
		display: flow-root;
		margin-block-end: 0;
	}
	.m-post__name :global(summary) {
		font: 600 16px/1.35 var(--font-ui);
	}
	.m-post__speaker,
	.m-post__name,
	.m-post__author {
		overflow-wrap: anywhere;
	}
	.m-post__author a {
		color: inherit;
	}
	a {
		text-decoration: none;
	}
	a:hover {
		text-decoration: underline;
	}
	time {
		white-space: normal;
		max-width: 16ch;
		line-height: 1.35;
		overflow-wrap: anywhere;
	}
	.quick {
		display: flex;
		opacity: 0;
		transition: opacity var(--dur-effects-fast) var(--ease-effects-fast);
	}
	article:is(:hover, :focus-within) .quick {
		opacity: 1;
	}
	.m-field__help {
		margin: 0;
		padding: 4px 12px;
	}
	dialog {
		margin: auto;
		max-width: min(90vw, 44rem);
	}
	dialog pre {
		overflow: auto;
		max-height: 60dvh;
		font: var(--text-mono);
	}
	@media (hover: none) {
		.quick {
			display: none;
		}
	}
	@container stream (max-width: 660px) {
		.quick {
			display: none;
		}
		.m-post__header {
			grid-template-areas: 'mini speaker meta' 'mini author author';
		}
		:global([data-portrait='none']) .m-post__header {
			grid-template-areas: 'speaker meta' 'author author';
		}
		time {
			max-width: 12ch;
			font-size: 12px;
		}
	}
	@container stream (max-width: 380px) {
		.m-post__header {
			grid-template-columns: auto minmax(0, 1fr) auto;
			grid-template-areas: 'mini speaker meta' 'author author author';
			column-gap: 5px;
		}
		.m-post__root--lane_ooc {
			grid-template-columns: minmax(0, 1fr);
		}
		.m-post__portrait--lane_ooc {
			display: none;
		}
		.m-post__mini--lane_ooc {
			display: block;
		}
		.m-post__meta {
			margin: 0;
		}
	}
</style>
