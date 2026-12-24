<script lang="ts">
	import { resolve } from '$app/paths';
	import { Menu } from '@ark-ui/svelte/menu';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import { levels, type Item, type Change } from '#lib/inbox/client.js';

	let {
		item,
		now,
		busy,
		save,
		date
	}: {
		date?: string;
		item: Item;
		now: number;
		busy: boolean;
		save: (patch: Change) => Promise<void>;
	} = $props();

	const player = $derived(item.role === 'player');
	const reply = $derived(item.kind === 'reply');
	let trigger = $state<Element | null>(null);
	const watchLabel = $derived(item.following ? 'Stop watching scene' : 'Watch scene');
	const readLabel = $derived(item.read ? 'Mark as unread' : 'Mark as read');
	const choices = [...levels, ['inherit', 'Use World setting', 'public']] as const;
	const selected = $derived(item.levelOverride ?? 'inherit');
	const current = $derived(levels.find(([id]) => id === item.level));
	const target = $derived({ world: item.world, scene: item.scene });

	async function choose({ value }: Menu.SelectionDetails) {
		if (busy) return;

		if (value === 'read') await save({ id: item.id, read: !item.read });
		else if (value === 'watch') await save({ ...target, following: !item.following });
		else {
			const level = choices.find(([id]) => id === value)?.[0];

			if (level && level !== selected) await save({ ...target, level });
		}

		// The menu can’t return focus to a disabled trigger during the save.
		if (document.activeElement === document.body && trigger instanceof HTMLElement) trigger.focus();
	}

	function timestamp(createdAt: string, label: string) {
		const minutes = Math.floor((now - Date.parse(createdAt)) / 60_000);

		if (!Number.isFinite(minutes) || minutes < 0 || minutes >= 7 * 24 * 60)
			return label.split(' · ')[0];

		if (minutes < 1) return 'Now';

		if (minutes < 60) return `${minutes}m`;
		const hours = Math.floor(minutes / 60);

		return hours < 24 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
	}
</script>

<div class="row">
	<a
		class="m-inbox-item__root m-inbox-item__root--unread_{!item.read}"
		data-sveltekit-preload-data="false"
		href={resolve(`/w/[world]/play/[scene]?from=${item.epoch}:${item.seq}`, {
			world: encodeURIComponent(item.world),
			scene: encodeURIComponent(item.scene)
		})}
	>
		<span class="m-inbox-item__world"
			><span class="m-avatar m-avatar--kind_world m-avatar--size_sm" aria-hidden="true"
				>{item.worldName.match(/^./u)?.[0].toUpperCase()}</span
			></span
		>
		<span class="m-inbox-item__main">
			<span class="m-inbox-item__kind" class:reply>
				<span class="m-icon" aria-hidden="true">{reply ? 'reply' : 'forum'}</span>
				{reply ? 'Reply to you' : 'Post'}
				<span class="m-inbox-item__in"><bdi>{item.worldName}</bdi></span>
			</span>
			<span class="m-inbox-item__title m-inbox-item__title--unread_{!item.read}">
				{#if !item.read}<span class="m-visually-hidden">Unread: </span>{/if}<bdi>{item.title}</bdi>
			</span>
			{#if item.excerpt}
				<SafePost author={item.author} text={item.excerpt} preview>
					<span class="m-inbox-item__excerpt" dir="auto">{item.excerpt}</span>
				</SafePost>
			{/if}
		</span>
		{#if item.createdAt && date}
			<time class="m-inbox-item__side" datetime={item.createdAt} title={date}>
				<span aria-hidden="true">{timestamp(item.createdAt, date)}</span>
				<span class="m-visually-hidden">{date}</span>
			</time>
		{/if}
	</a>
	<div class="controls">
		<span
			class="m-role"
			title={player ? 'You’ve posted in this World' : 'You watch this World or scene'}
		>
			<span class="m-icon" aria-hidden="true">{player ? 'person' : 'visibility'}</span>{player
				? 'Player'
				: 'Watching'}
		</span>
		{@render menu()}
	</div>
</div>

{#snippet menu()}
	<Menu.Root
		onSelect={choose}
		loopFocus
		lazyMount
		unmountOnExit
		positioning={{ placement: 'bottom-end', gutter: 4 }}
	>
		<Menu.Trigger
			class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
			bind:ref={trigger}
			disabled={busy}
			aria-label={`Notifications for ${item.title}: ${current?.[1]}`}
			title={`Notifications: ${current?.[1]}`}
		>
			<span class="m-icon" aria-hidden="true">{current?.[2]}</span>
		</Menu.Trigger>
		<Menu.Positioner class="inbox-anchor">
			<Menu.Content
				class="m-menu__root inbox-actions"
				aria-label={`Notifications for ${item.title}`}
			>
				<Menu.RadioItemGroup value={selected}>
					<Menu.ItemGroupLabel class="m-menu__label">Notify me about this scene</Menu.ItemGroupLabel
					>
					{#each choices as [level, label, icon] (level)}
						<Menu.RadioItem class="m-menu__item" value={level} valueText={label}>
							<span class="m-icon" aria-hidden="true">{icon}</span>
							<span
								>{label}
								{#if level === 'replies'}<small>Only replies to your posts</small>
								{:else if level === 'mute'}<small>Hide this scene’s posts from Inbox</small>
								{:else if level === 'inherit' && !item.levelOverride}<small>{current?.[1]}</small>
								{/if}
							</span>
							{#if selected === level}<span class="m-icon check" aria-hidden="true">check</span
								>{/if}
						</Menu.RadioItem>
					{/each}
				</Menu.RadioItemGroup>
				<Menu.Separator class="m-menu__separator" />
				<Menu.Item class="m-menu__item" value="watch" valueText={watchLabel}>
					<span class="m-icon" aria-hidden="true">visibility</span>{watchLabel}
				</Menu.Item>
				<Menu.Item class="m-menu__item" value="read" valueText={readLabel}>
					<span class="m-icon" aria-hidden="true"
						>{item.read ? 'mark_chat_unread' : 'mark_email_read'}</span
					>
					{readLabel}
				</Menu.Item>
			</Menu.Content>
		</Menu.Positioner>
	</Menu.Root>
{/snippet}

<style>
	:global(.inbox-anchor) {
		z-index: 20;
	}
	:global(.inbox-actions) {
		width: min(300px, calc(100vw - 24px));
		max-height: calc(100dvh - var(--chrome-offset) - 48px);
		overflow: auto;
		overscroll-behavior: contain;
	}
	:global(.inbox-actions .m-menu__item) {
		padding-block: 8px;
	}
	:global(.inbox-actions .m-menu__item[data-highlighted]) {
		outline: 2px solid var(--focus);
		outline-offset: -2px;
	}
	small {
		display: block;
		color: var(--ink-muted);
		font: 400 12.5px/16px var(--font-ui);
	}
	.check {
		margin-inline-start: auto;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		align-items: start;
		box-shadow: inset 0 -1px 0 var(--line);
	}
	.row:hover,
	.row:focus-within {
		background-color: color-mix(in oklab, var(--ink) 4%, transparent);
	}
	a.m-inbox-item__root {
		box-shadow: none;
		background-image: none;
		overflow-wrap: anywhere;
	}
	.reply {
		color: var(--accent-ink);
	}
	.controls {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 8px 8px 0 0;
	}
	time.m-inbox-item__side {
		max-width: 145px;
		white-space: normal;
		text-align: end;
	}
	@media (max-width: 760px) {
		a.m-inbox-item__root {
			column-gap: 8px;
			padding-inline: 8px;
		}
		time.m-inbox-item__side {
			max-width: 7ch;
		}
		.m-role {
			display: none;
		}
	}
</style>
