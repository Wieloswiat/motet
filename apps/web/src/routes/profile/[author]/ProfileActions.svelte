<script lang="ts">
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_profile as record,
		type at_motet_pilot_getprofile as get
	} from '@motet/lexicons';
	import ReportForm from '#lib/moderation/ReportForm.svelte';
	import SafetyPanel from '#lib/moderation/SafetyPanel.svelte';
	import Actions from '../../w/[world]/play/[scene]/Actions.svelte';

	let {
		profile,
		name,
		handle,
		actor
	}: { profile: get.View; name: string; handle?: string; actor?: string } = $props();

	const choices = [
		['record', 'data_object', 'View record'],
		['safety', 'shield', 'Mute or block'],
		['report', 'report', 'Report account']
	] as const;

	const subject = $derived(profile.author);
	const other = $derived(actor && actor !== subject);
	const path = $derived(resolve('/profile/[author]', { author: encodeURIComponent(subject) }));
	let panel = $state<(typeof choices)[number][0]>();
	let notice = $state('');

	async function copy() {
		notice = '';

		try {
			await navigator.clipboard.writeText(handle ?? subject);
			notice = handle ? 'Handle copied.' : 'Account ID copied.';
		} catch {
			notice = 'Select the text on the profile to copy it manually.';
		}
	}
</script>

<Actions label="More for {name}" {path}>
	{#snippet children(close)}
		<button class="m-menu__item" type="button" onclick={copy}>
			<span class="m-icon" aria-hidden="true">content_copy</span>{handle
				? 'Copy handle'
				: 'Copy ID'}
		</button>
		<div class="m-field__help" role="status">{notice}</div>
		{#each choices as [action, icon, label] (action)}
			{#if action === 'record' || other}
				{#if action === 'safety'}<hr class="m-menu__separator" />{/if}
				<button
					class="m-menu__item"
					type="button"
					data-tone={action === 'report' ? 'danger' : undefined}
					aria-haspopup="dialog"
					onclick={() => {
						close();
						panel = action;
					}}
				>
					<span class="m-icon" aria-hidden="true">{icon}</span>{label}
				</button>
			{/if}
		{/each}
	{/snippet}
</Actions>

{#if panel === 'report' && actor && other}
	<ReportForm {actor} {subject} {handle} close={() => (panel = undefined)} />
{:else if panel === 'record' || (panel === 'safety' && actor && other)}
	<dialog
		class="m-dialog__root"
		aria-labelledby="profile-action"
		onclose={() => (panel = undefined)}
		{@attach (node) => node.showModal()}
	>
		<h2 class="m-dialog__title" id="profile-action">
			{panel === 'record' ? 'Record details' : handle ? `@${handle}` : subject}
		</h2>
		{#if panel === 'record'}
			<dl class="m-dialog__body">
				<dt>Address</dt>
				<dd>at://{subject}/{record.ProfileNsid}/self</dd>
				<dt>Version</dt>
				<dd>{profile.cid}</dd>
			</dl>
		{:else if actor}
			<SafetyPanel {actor} {subject} />
		{/if}
		<form method="dialog" class="m-dialog__actions">
			<button class="m-button m-button--variant_tonal" type="submit">Close</button>
		</form>
	</dialog>
{/if}

<style>
	dialog {
		overflow-wrap: anywhere;
	}
	.m-field__help:not(:empty) {
		padding: 6px 12px;
	}
	dd {
		font-family: var(--font-mono);
		color: var(--ink);
		margin: 0 0 8px;
	}
</style>
