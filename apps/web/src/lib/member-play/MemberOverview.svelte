<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import PinnedAnnouncements from '#lib/campaign/PinnedAnnouncements.svelte';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import WorldAbout from '#lib/world-management/WorldAbout.svelte';
	import LegacyHistory from './LegacyHistory.svelte';

	let {
		actor,
		onDenied,
		world,
		details,
		archived,
		converted,
		owner,
		onplay
	}: {
		actor: string;
		onDenied?: () => void;
		world: string;
		details: defs.Details;
		archived: boolean;
		converted?: boolean;
		owner: boolean;
		onplay: () => void;
	} = $props();

	const language = $derived(details.config?.language);
</script>

<WorldAbout
	world={{ did: world, description: details.description, config: details.config }}
	scenesFirst
>
	<div class="table">
		<span class="m-meta">
			<span class="m-icon m-icon--sm" aria-hidden="true">{owner ? 'shield_person' : 'person'}</span>
			{owner ? 'World owner' : 'Member'}
		</span>
		{#if language}
			<span class="m-meta">
				<span class="m-icon m-icon--sm" aria-hidden="true">translate</span>
				<bdi>{languages.find(({ code }) => code === language)?.name ?? language}</bdi>
			</span>
		{/if}
		<button class="m-button m-button--variant_filled" type="button" onclick={onplay}>
			<span class="m-icon" aria-hidden="true">forum</span>
			{archived ? 'Read scenes' : 'Find scenes'}
		</button>
	</div>
	<PinnedAnnouncements {actor} {world} membersOnly {onDenied} />
	{#if converted === true}<LegacyHistory {actor} {world} {onDenied} />{/if}
</WorldAbout>

<style>
	.table {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px 20px;
	}
	.m-meta {
		color: var(--ink-muted);
		white-space: normal;
		min-width: 0;
	}
	button {
		margin-inline-start: auto;
	}
</style>
