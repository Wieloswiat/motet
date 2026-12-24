<script lang="ts">
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';

	let { account }: { account: Account } = $props();
	const preferences = localPreferences();

	const handle = $derived(
		account.handle && account.handle !== 'handle.invalid' ? account.handle : null
	);

	let notice = $state('');

	async function copy(value: string) {
		try {
			await navigator.clipboard.writeText(value);
			notice = value === account.did ? 'Account ID copied.' : 'Handle copied.';
		} catch {
			notice = 'Select the text to copy it manually.';
		}
	}
</script>

<div class="identity">
	<span class="m-avatar m-avatar--kind_account m-avatar--size_lg" aria-hidden="true">
		{accountLabel(account)[0]?.toUpperCase()}
	</span>
	<div>
		<strong>{handle ? `@${handle}` : accountLabel(account)}</strong>
		<span>{handle ? 'Current account' : 'No verified handle'}</span>
	</div>
	{#if handle}
		<button
			class="m-button m-button--variant_outline m-button--size_sm"
			type="button"
			onclick={() => copy(account.handle)}
		>
			<span class="m-icon" aria-hidden="true">content_copy</span> Copy handle
		</button>
	{/if}
</div>

<dl class="m-datalist__root m-datalist__root--variant_ruled">
	{#if typeof account.accountHost === 'string'}
		<div class="m-datalist__item m-datalist__item--variant_ruled">
			<dt class="m-datalist__label">Account host</dt>
			<dd class="m-datalist__value">
				<span class="m-icon m-icon--sm" aria-hidden="true">dns</span>
				{account.accountHost}
			</dd>
		</div>
	{/if}
	<div class="m-datalist__item m-datalist__item--variant_ruled">
		<dt class="m-datalist__label">Account ID</dt>
		<dd class="m-datalist__value">
			<code>{account.did}</code>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={() => copy(account.did)}
			>
				<span class="m-icon" aria-hidden="true">content_copy</span> Copy ID
			</button>
		</dd>
	</div>
	<div class="m-datalist__item m-datalist__item--variant_ruled">
		<dt class="m-datalist__label">Signed in</dt>
		<dd class="m-datalist__value">
			{#if typeof account.signedInAt === 'string'}
				<span
					>This browser, since <time datetime={account.signedInAt}
						>{preferences.dateLabel(account.signedInAt)}</time
					></span
				>
			{:else}
				This browser
			{/if}
		</dd>
	</div>
</dl>
{#if notice}<p role="status">{notice}</p>{/if}

<style>
	.identity,
	dd {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	.identity {
		gap: 16px;
		border-radius: var(--radius-lg);
		padding: 16px;
		background: var(--surface-quiet);
		color: var(--ink-muted);
	}
	.identity div {
		display: grid;
		gap: 2px;
		flex: 1 1 160px;
	}
	strong {
		color: var(--ink);
		font: 600 16px/24px var(--font-ui);
	}
	dl {
		margin-top: 20px;
	}
	code {
		user-select: all;
		font: 500 13px/20px var(--font-mono);
	}
	p {
		margin: 8px 0 0;
		color: var(--ink-muted);
	}
	@container (max-width: 430px) {
		.identity {
			row-gap: 8px;
		}
		.identity button {
			margin-inline-start: 72px;
		}
	}
	@container (max-width: 720px) {
		dl {
			--label-w: minmax(88px, 26%);
		}
	}
</style>
