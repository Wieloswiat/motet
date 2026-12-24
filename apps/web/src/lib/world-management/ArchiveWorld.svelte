<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { nameTooLong } from '#lib/text.js';

	let {
		settings,
		dirty,
		locked,
		change
	}: {
		settings: defs.Settings;
		dirty: boolean;
		locked: boolean;
		change: () => void;
	} = $props();

	const id = $props.id();
	let dialog: HTMLDialogElement;
	const archived = $derived(settings.details.config?.archived === true);
	const rename = $derived(!archived && nameTooLong(settings.details.displayName));
	const disabled = $derived(locked || dirty || rename);
</script>

<div class="row">
	<div>
		<strong>{archived ? 'Reopen the World' : 'Archive the World'}</strong>
		<p class="m-field__help">
			{#if archived}
				Resume play and edit settings again.
			{:else}
				Everyone keeps their reading access. Nobody can post. You can reopen the World.
			{/if}
		</p>
		{#if dirty}
			<p>Save or discard your changes first.</p>
		{:else if rename}
			<p>Shorten the World name to 64 characters in About and rules first.</p>
		{/if}
	</div>
	<button
		class="m-button m-button--variant_outline"
		type="button"
		{disabled}
		onclick={() => dialog.showModal()}
	>
		<span class="m-icon" aria-hidden="true">{archived ? 'play_arrow' : 'archive'}</span>
		{archived ? 'Reopen' : 'Archive'}
	</button>
</div>

<dialog
	class="m-dialog__root"
	bind:this={dialog}
	aria-labelledby="{id}-title"
	aria-describedby="{id}-consequences"
>
	<h2 class="m-dialog__title" id="{id}-title">
		{archived ? 'Reopen' : 'Archive'} <bdi>{settings.details.displayName}</bdi>?
	</h2>
	<p class="m-dialog__body" id="{id}-consequences">
		{#if archived}
			Cast members can post again in open scenes. The saved joining rules apply again.
		{:else}
			Nobody can join, open scenes or post until you reopen the World. Posts already sent may still
			appear.
			{#if !settings.membersOnly}Public posts stay public.{/if}
			Archiving doesn’t make a backup.
		{/if}
		Membership and reading access won’t change.
	</p>
	<div class="m-dialog__actions">
		<button class="m-button m-button--variant_text" type="button" onclick={() => dialog.close()}
			>Cancel</button
		>
		<button
			class="m-button m-button--variant_filled"
			type="button"
			{disabled}
			onclick={() => {
				dialog.close();
				change();
			}}>{archived ? 'Confirm reopen' : 'Confirm archive'}</button
		>
	</div>
</dialog>

<style>
	.row {
		display: flex;
		gap: 16px;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		max-width: 680px;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
	}
	.row > div {
		display: grid;
		gap: 2px;
		flex: 1 1 260px;
	}
	.row p {
		margin: 0;
	}
	dialog {
		margin: auto;
		overflow-wrap: anywhere;
	}
	dialog p {
		margin-block-start: 8px;
	}
</style>
