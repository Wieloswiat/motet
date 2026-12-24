<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import { exportBackup, verifyBackup } from '#lib/owner-key/index.js';

	let {
		key,
		worldDid,
		handle,
		rotationKey,
		saved = false,
		onsaved,
		onverified
	}: {
		key?: CryptoKeyPair;
		worldDid: string;
		handle?: string;
		rotationKey: string;
	} & (
		| { saved?: never; onsaved: () => void; onverified?: never }
		| { saved?: boolean; onsaved?: never; onverified: () => Promise<void> | void }
	) = $props();

	let downloadPassphrase = $state('');
	let showDownloadPassphrase = $state(false);
	let verifyPassphrase = $state('');
	let showVerifyPassphrase = $state(false);
	let changingPassphrase = $state(false);
	let backupFile = $state<File | null>(null);
	let backupDownloads = $state(0);
	let confirmed = $state(false);
	let confirmation = $state<HTMLInputElement | null>(null);
	let downloadPassphraseInput = $state<HTMLInputElement | null>(null);
	let backupFileInput = $state<HTMLInputElement | null>(null);
	let changePassphraseButton = $state<HTMLButtonElement | null>(null);
	let busy = $state(false);
	let message = $state('');
	let active = true;

	onDestroy(() => {
		active = false;
	});

	function changeBackupPassphrase(): void {
		changingPassphrase = true;
		message = '';
		void tick().then(() => downloadPassphraseInput?.focus());
	}

	function cancelPassphraseChange(): void {
		changingPassphrase = false;
		downloadPassphrase = '';
		showDownloadPassphrase = false;
		message = '';
		void tick().then(() => changePassphraseButton?.focus());
	}

	async function downloadBackup(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (busy || !downloadPassphrase || !key || !handle) return;

		busy = true;
		message = '';

		try {
			const backup = await exportBackup({
				key,
				worldDid,
				passphrase: downloadPassphrase
			});

			if (!active) return;

			const url = URL.createObjectURL(new Blob([backup], { type: 'application/json' }));
			const link = document.createElement('a');

			link.href = url;
			link.download = `${handle}-owner-key.json`;
			link.click();
			window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
			// Check the newly downloaded copy rather than a file selected before changing the passphrase.
			backupFile = null;
			verifyPassphrase = '';
			showVerifyPassphrase = false;
			downloadPassphrase = '';
			showDownloadPassphrase = false;
			changingPassphrase = false;
			backupDownloads += 1;
			confirmed = false;
			void tick().then(() => (confirmation ?? backupFileInput)?.focus());
		} catch {
			message = 'Could not download the backup. Try again before leaving this page.';
		} finally {
			busy = false;
		}
	}

	async function confirmBackup(): Promise<void> {
		if (busy || changingPassphrase || backupFile === null) return;

		busy = true;
		message = '';

		try {
			await verifyBackup(await backupFile.text(), verifyPassphrase, {
				worldDid,
				didKey: rotationKey
			});
			verifyPassphrase = '';
			backupFile = null;
		} catch {
			message = 'Could not verify backup. Check the file and passphrase.';

			return;
		} finally {
			busy = false;
		}

		if (active) await onverified?.();
	}

	function submitBackupVerification(event: SubmitEvent): void {
		event.preventDefault();
		void confirmBackup();
	}
</script>

{#if key}
	<p id="backup-warning">
		{#if onsaved}
			Only you have this key. It protects the World’s identity, not its posts. Save the encrypted
			file and passphrase separately.
		{:else}
			This file protects your World’s identity, not its posts. Keep it separate from its passphrase.
		{/if}
	</p>
	{#if (!saved && backupDownloads === 0) || changingPassphrase}
		<form class="download" onsubmit={downloadBackup}>
			<div class="m-field__root">
				<label class="m-field__label" for="download-passphrase">
					{changingPassphrase ? 'New backup passphrase' : 'Choose a backup passphrase'}
				</label>
				<div class="m-input__root">
					<input
						class="m-input__control"
						id="download-passphrase"
						type={showDownloadPassphrase ? 'text' : 'password'}
						bind:this={downloadPassphraseInput}
						bind:value={downloadPassphrase}
						autocomplete="new-password"
						aria-describedby="backup-warning"
						disabled={busy}
						required
					/>
					<span class="m-input__addon" data-side="end">
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							aria-label={`${showDownloadPassphrase ? 'Hide' : 'Show'} download passphrase`}
							onclick={() => (showDownloadPassphrase = !showDownloadPassphrase)}
						>
							{showDownloadPassphrase ? 'Hide' : 'Show'}
						</button>
					</span>
				</div>
			</div>
			<div class="backup-actions">
				<button
					class="m-button m-button--variant_filled"
					type="submit"
					disabled={busy || !downloadPassphrase}
					>{busy ? 'Preparing backup…' : onsaved ? 'Download World key' : 'Download backup'}</button
				>
				{#if changingPassphrase}
					<button
						class="m-button m-button--variant_text"
						type="button"
						disabled={busy}
						onclick={cancelPassphraseChange}>Cancel</button
					>
				{/if}
			</div>
		</form>
	{:else}
		<button
			class="m-button m-button--variant_text m-button--size_sm action"
			type="button"
			bind:this={changePassphraseButton}
			onclick={changeBackupPassphrase}
			disabled={busy}
			>{onsaved || saved ? 'Download another copy' : 'Use a different passphrase'}</button
		>
		{#if onsaved}
			<label class="confirmation">
				<input type="checkbox" bind:this={confirmation} bind:checked={confirmed} />
				I saved the file and passphrase separately.
			</label>
			<button
				class="m-button m-button--variant_filled action"
				type="button"
				disabled={!confirmed || busy}
				onclick={onsaved}>Create World</button
			>
		{/if}
	{/if}
{/if}
{#if onverified && (!key || saved || backupDownloads > 0)}
	{#key backupDownloads}
		<form class="verify" aria-labelledby="verify-heading" onsubmit={submitBackupVerification}>
			<h3 id="verify-heading">Check your backup</h3>
			<p class="cw-note">Choose the downloaded file and enter its passphrase.</p>
			<div class="m-field__root">
				<label class="m-field__label" for="backup-file">Backup file</label>
				<input
					id="backup-file"
					bind:this={backupFileInput}
					type="file"
					accept=".json,application/json"
					disabled={busy || changingPassphrase}
					required
					onchange={(event) => {
						backupFile = event.currentTarget.files?.[0] ?? null;
					}}
				/>
			</div>
			<div class="m-field__root">
				<label class="m-field__label" for="verify-passphrase">Backup passphrase</label>
				<div class="m-input__root">
					<input
						class="m-input__control"
						id="verify-passphrase"
						type={showVerifyPassphrase ? 'text' : 'password'}
						bind:value={verifyPassphrase}
						autocomplete="off"
						disabled={busy || changingPassphrase}
						required
					/>
					<span class="m-input__addon" data-side="end">
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							aria-label={`${showVerifyPassphrase ? 'Hide' : 'Show'} verification passphrase`}
							onclick={() => (showVerifyPassphrase = !showVerifyPassphrase)}
						>
							{showVerifyPassphrase ? 'Hide' : 'Show'}
						</button>
					</span>
				</div>
			</div>
			<button
				class="m-button m-button--variant_filled action"
				type="submit"
				disabled={busy || changingPassphrase || backupFile === null || !verifyPassphrase}
				>{busy && !changingPassphrase ? 'Verifying…' : 'Verify backup'}</button
			>
		</form>
	{/key}
{/if}
{#if message}<p role="alert">{message}</p>{/if}

<style>
	input[type='file'] {
		max-width: 100%;
	}
	p {
		margin: 0;
	}
	.action {
		align-self: flex-start;
	}
	.cw-note {
		margin: 0;
		font-size: 13px;
		line-height: 18px;
		color: var(--ink-muted);
	}
	.confirmation {
		display: flex;
		align-items: center;
		gap: 10px;
		cursor: pointer;
	}
	.confirmation input {
		flex: none;
		width: 18px;
		height: 18px;
	}
	.backup-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 12px;
	}
	.download,
	.verify {
		display: flex;
		flex-direction: column;
		gap: 14px;
	}
	.verify {
		border-top: 1px solid var(--line);
		padding-top: 20px;
	}
	.verify h3 {
		margin: 0;
		font: 600 17px/24px var(--font-ui);
	}
</style>
