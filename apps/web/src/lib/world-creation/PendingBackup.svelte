<script lang="ts">
	import WorldOwnerBackup from '#lib/components/WorldOwnerBackup.svelte';
	import { forgetDownload, pendingRotation } from './receipt.js';

	let {
		actor,
		world,
		key,
		handle,
		rotationKey,
		onverified
	}: {
		actor: string;
		world: string;
		key?: CryptoKeyPair;
		handle?: string;
		rotationKey?: string;
		onverified?: () => void;
	} = $props();

	let stored = $state<string | null>(null);
	const rotation = $derived(rotationKey ?? stored);
	let verified = $state(false);

	$effect(() => {
		stored = pendingRotation(actor, world);
		verified = false;
	});
</script>

{#if verified}
	<p role="status">Backup verified</p>
{:else if rotation}
	{#key rotation}
		<details>
			<summary>Setup incomplete · Check your backup</summary>
			<div class="check">
				<WorldOwnerBackup
					{key}
					{handle}
					saved
					worldDid={world}
					rotationKey={rotation}
					onverified={() => {
						forgetDownload(actor, world);
						verified = true;
						onverified?.();
					}}
				/>
			</div>
		</details>
	{/key}
{/if}

<style>
	details {
		max-width: 560px;
		padding: 14px 18px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
	}
	.check {
		display: flex;
		flex-direction: column;
		gap: 14px;
		margin-top: 14px;
	}
	summary {
		cursor: pointer;
		font: 600 14px/20px var(--font-ui);
	}
</style>
