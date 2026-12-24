<script module lang="ts">
	export function policyLabel(policy: string) {
		if (policy === 'open') return 'Open to join';

		if (policy === 'approval') return 'Applications';

		return 'Invitation only';
	}
</script>

<script lang="ts">
	import { compileWorld } from '@motet/design/engine';
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { MediaQuery } from 'svelte/reactivity';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import { declarations, themeRecord } from '#lib/motet/theme.js';

	let { details, owner, handle }: { details: defs.Details; owner: string; handle: string | null } =
		$props();

	const contrast = new MediaQuery('(prefers-contrast: more)');
	const record = $derived(themeRecord(details.config?.theme));

	const preview = $derived(
		compileWorld(record, {
			mode: record.palette.mode ?? 'light',
			contrast: contrast.current ? 'high' : 'standard'
		})
	);

	const language = $derived(languages.find((entry) => entry.code === details.config?.language));
	const title = $derived(details.displayName.trim());

	const initials = $derived(
		title
			.split(/\s+/u)
			.slice(0, 2)
			.map((word) => Array.from(word)[0])
			.join('')
			.toUpperCase()
	);
</script>

<div class="preview m-marked" {...preview.attrs} style={declarations(preview.vars)}>
	<span class="banner" aria-hidden="true"></span>
	<div class="body">
		<span class="m-avatar m-avatar--kind_world m-avatar--size_lg" aria-hidden="true"
			>{initials || 'W'}</span
		>
		<div>
			<h2 class="m-world__sceneTitle" dir="auto">{title || 'Your World'}</h2>
			{#if handle}<bdi>@{handle}</bdi>{/if}
		</div>
		<div class="meta">
			<span class="m-meta"
				><span class="m-icon m-icon--sm" aria-hidden="true">shield_person</span><bdi>{owner}</bdi
				></span
			>
			<span class="m-meta"
				><span class="m-icon m-icon--sm" aria-hidden="true"
					>{details.joinPolicy === 'invite' ? 'lock' : 'person_add'}</span
				>{policyLabel(details.joinPolicy)}</span
			>
			{#if language}<span class="m-meta"
					><span class="m-icon m-icon--sm" aria-hidden="true">translate</span><bdi
						>{language.name}</bdi
					></span
				>{/if}
		</div>
		{#if details.description?.trim()}<p dir="auto">{details.description.trim()}</p>{/if}
	</div>
</div>

<style>
	.preview {
		overflow: hidden;
		overflow-wrap: anywhere;
		background: var(--surface);
		color: var(--ink);
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
		box-shadow: var(--elevation-2), var(--edge-light);
	}
	.banner {
		display: block;
		height: 96px;
		background: linear-gradient(120deg, var(--accent-soft), var(--ornament-soft), var(--accent));
	}
	.body {
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding: 0 18px 18px;
	}
	.m-avatar {
		margin-top: -28px;
		box-shadow: 0 0 0 4px var(--surface);
	}
	h2 {
		margin: 0;
		font-size: calc(24px * var(--display-adjust, 1));
	}
	.meta {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 12px;
	}
	.meta,
	bdi {
		font-size: 13px;
		color: var(--ink-muted);
	}
	.m-meta {
		min-width: 0;
		white-space: normal;
	}
	p {
		margin: 0;
		white-space: pre-line;
		font: 400 16px/1.5 var(--font-reading);
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 6;
		line-clamp: 6;
		overflow: hidden;
	}
</style>
