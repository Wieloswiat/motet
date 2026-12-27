<script lang="ts">
	import { at_motet_pilot_deleteworld as api } from '@motet/lexicons';
	import { onDestroy } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';

	let {
		world,
		name,
		actor,
		disabled = false,
		ondeleted
	}: {
		world: string;
		name: string;
		actor: string;
		disabled?: boolean;
		ondeleted: () => void;
	} = $props();

	const id = $props.id();
	const controller = new AbortController();
	let dialog: HTMLDialogElement;
	let typed = $state('');
	let busy = $state(false);
	let renew = $state(false);
	let issue = $state('');
	const matches = $derived(typed.trim() === name.trim());

	export function isBusy(): boolean {
		return busy;
	}

	function open() {
		typed = '';
		issue = '';
		dialog.showModal();
	}

	async function remove(event: SubmitEvent) {
		event.preventDefault();

		if (busy || !matches) return;
		busy = true;
		issue = '';
		const { signal } = controller;

		try {
			const reply = await procedure<api.DeleteWorldInput, api.DeleteWorldOutput>(
				api.DeleteWorldNsid,
				{ world, actor },
				signal
			);

			if (signal.aborted) return;

			if (reply.world !== world) throw new Error('Unconfirmed deletion');
			dialog.close();
			ondeleted();
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') {
				dialog.close();
				renew = true;
			} else if (code === 'AuthRequired') issue = 'Reload to check the signed-in account.';
			else if (code === 'Forbidden') issue = 'This account can’t delete this World.';
			// Deleting twice is safe, so a lost reply needs no separate check.
			else issue = 'We couldn’t confirm the deletion. Try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	onDestroy(() => controller.abort());
</script>

{#if renew}
	<p>Update permissions with your account provider to delete Worlds.</p>
	<div><RenewSession {actor} /></div>
{:else}
	<div>
		<button
			class="m-button m-button--variant_outline m-button--tone_danger"
			type="button"
			{disabled}
			onclick={open}
		>
			<span class="m-icon" aria-hidden="true">delete</span>Delete World
		</button>
	</div>
{/if}

<dialog
	class="m-dialog__root"
	bind:this={dialog}
	aria-labelledby="{id}-title"
	aria-describedby="{id}-consequences"
	oncancel={(event) => {
		if (busy) event.preventDefault();
	}}
>
	<h2 class="m-dialog__title" id="{id}-title">Delete <bdi>{name}</bdi>?</h2>
	<form onsubmit={remove} autocomplete="off">
		<p class="m-dialog__body" id="{id}-consequences">
			This removes its scenes, settings, members and applications for good. Posts stay in their
			authors’ accounts.
		</p>
		<label class="m-field__root">
			<span class="m-field__label">Type <bdi>{name}</bdi> to confirm</span>
			<span class="m-input__root"
				><input class="m-input__control" disabled={busy} bind:value={typed} /></span
			>
		</label>
		{#if issue}<p role="alert">{issue}</p>{/if}
		<div class="m-dialog__actions">
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={busy}
				onclick={() => dialog.close()}>Cancel</button
			>
			<button
				class="m-button m-button--variant_filled m-button--tone_danger"
				type="submit"
				disabled={busy || !matches}>{busy ? 'Deleting…' : 'Delete for good'}</button
			>
		</div>
	</form>
</dialog>

<style>
	dialog {
		margin: auto;
		overflow-wrap: anywhere;
	}
	form {
		display: grid;
		gap: 16px;
	}
	p {
		margin: 0;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
