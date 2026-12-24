<script lang="ts">
	import { flushSync, onMount, untrack } from 'svelte';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { inboxEmail, type Action, type Enrollment } from './inbox-email.js';

	let { did }: { did: string } = $props();
	let enrollment = $state.raw<Enrollment>();
	let pending = $state.raw<AbortController>();
	let issue = $state('');
	let field = $state<HTMLInputElement>();
	const busy = $derived(!!pending);
	const current = $derived(enrollment?.actor === did ? enrollment : undefined);
	const lifetime = clearOnLeave(clear);

	function clear() {
		pending?.abort();
		pending = undefined;

		if (field) field.value = '';
		enrollment = undefined;
		issue = '';
	}

	onMount(() => {
		window.addEventListener('motet:changing-account', () => flushSync(clear), { signal: lifetime });
	});

	$effect(() => {
		const actor = did;
		untrack(() => void send(actor, { action: 'status' }));

		return clear;
	});

	function failed(status: number, action: Action['action']) {
		if (status === 400 && (action === 'request' || action === 'verify')) {
			issue =
				action === 'request' ? 'Check the email address.' : 'Invalid code. Check the eight digits.';

			return;
		}

		// Even a lost response can follow a committed change. Only offer a fresh read.
		enrollment = undefined;

		if (status === 401) {
			window.dispatchEvent(new Event('motet:stale-account'));
			issue = 'Your account changed or you signed out. Reload Settings.';
		} else if (status === 409)
			issue = 'The email setting changed or the code expired. Check again.';
		else if (status === 429) issue = 'Too many attempts. Wait before checking again.';
		else if (status === 503) issue = 'Email is unavailable. Check your status later.';
		else
			issue =
				action === 'status'
					? 'Couldn’t check your email status.'
					: 'Couldn’t confirm the change. Check your status before trying again.';
	}

	async function send(actor: string, input: Action) {
		if (busy || lifetime.aborted || document.hidden || actor !== did) return;
		pending = new AbortController();
		const { signal } = pending;
		const { action } = input;
		issue = '';

		try {
			const deadline = AbortSignal.any([signal, AbortSignal.timeout(20_000)]);
			const reply = await inboxEmail(actor, input, deadline);
			deadline.throwIfAborted();

			if (actor !== did) return;

			if ('error' in reply) failed(reply.error, action);
			else enrollment = reply;
		} catch {
			if (!signal.aborted && actor === did) failed(0, action);
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}

	function submit(event: SubmitEvent) {
		event.preventDefault();

		if (!field || !current || busy) return;
		const value = field.value.trim();
		field.value = '';

		if (current.state === 'off') void send(did, { action: 'request', address: value });
		else if (current.state === 'pending' && !current.paused)
			void send(did, { action: 'verify', revision: current.revision, code: value });
	}

	function remove() {
		if (current && 'revision' in current) {
			if (field) field.value = '';
			void send(did, { action: 'remove', revision: current.revision });
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(clear);
	}}
/>

<div class="email">
	<div class="heading">
		<span class="m-icon" aria-hidden="true">mail</span>
		<h4>Daily email reminder</h4>
		<span class="m-field__help" role="status">
			{#if busy}{current ? 'Saving…' : 'Checking…'}
			{:else if current?.state === 'unavailable'}Unavailable
			{:else if current?.state === 'off'}Off
			{:else if current?.state === 'reset'}Couldn’t read this setting
			{:else if current?.state === 'pending'}Not verified
			{:else if current?.state === 'daily'}Opted in{/if}
		</span>
	</div>
	{#if current && current.state !== 'unavailable' && current.state !== 'reset'}
		<p>
			Get a link to your Inbox for new unread public posts after verification. No story text. At
			most once every 24 hours, outside quiet hours.
		</p>
		{#if current.state === 'off'}
			<p>Sending a code won’t turn reminders on or change your sign-in email.</p>
			<form method="post" onsubmit={submit} autocomplete="off">
				<label class="m-field__root">
					<span class="m-field__label">Email address</span>
					<input
						bind:this={field}
						class="m-field__control"
						type="email"
						required
						autocomplete="off"
						disabled={busy}
					/>
				</label>
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="submit"
					disabled={busy}>Send code</button
				>
			</form>
		{:else if current.state === 'pending' || current.state === 'daily'}
			{#if current.hint}<p><bdi>{current.hint}</bdi></p>{/if}
			{#if current.paused}<p>Email delivery is paused.</p>{/if}
			{#if current.state === 'pending' && !current.paused}
				<form method="post" onsubmit={submit} autocomplete="off">
					<label class="m-field__root">
						<span class="m-field__label">8-digit email code</span>
						<input
							bind:this={field}
							class="m-field__control"
							type="text"
							inputmode="numeric"
							pattern={'[0-9]{8}'}
							required
							autocomplete="off"
							disabled={busy}
						/>
					</label>
					<button
						class="m-button m-button--variant_tonal m-button--size_sm"
						type="submit"
						disabled={busy}>Verify and enable</button
					>
				</form>
			{/if}
		{/if}
	{/if}
	{#if current && 'revision' in current}
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			disabled={busy}
			onclick={remove}
		>
			{#if current.state === 'reset'}Remove saved email setting
			{:else if current.state === 'pending'}Cancel verification
			{:else}Turn off and remove address{/if}
		</button>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if !current && !busy && !lifetime.aborted}
		<button
			class="m-button m-button--variant_outline m-button--size_sm"
			type="button"
			onclick={() => send(did, { action: 'status' })}>Check email status</button
		>
	{/if}
</div>

<style>
	.email {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		padding-block: 14px;
		border-bottom: 1px solid var(--line);
		overflow-wrap: anywhere;
	}
	.heading,
	form {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 12px;
	}
	h4 {
		margin: 0;
		font-weight: 600;
	}
	.m-field__help {
		margin-inline-start: auto;
	}
	.m-icon,
	p {
		color: var(--ink-muted);
	}
	p {
		margin: 0;
		font: 400 14px/20px var(--font-ui);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	form {
		align-items: end;
	}
	label {
		flex: 1 1 200px;
		min-width: 0;
		max-width: 380px;
	}
	button {
		justify-self: start;
		max-width: 100%;
		white-space: normal;
	}
</style>
