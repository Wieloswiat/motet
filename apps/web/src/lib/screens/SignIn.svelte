<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onMount, tick } from 'svelte';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import { world } from '#lib/motet/world.js';
	import { fullHandle, playerIdentifier } from '#lib/components/players.js';
	import {
		handlePrefix,
		searchHandles,
		suggestions,
		type Match,
		type Source
	} from './sign-in-hints.js';

	let {
		returnTo,
		signupHost,
		account,
		notice = '',
		playerDomain
	}: {
		returnTo: string;
		signupHost: string | null;
		account: Account | null;
		notice?: string;
		playerDomain?: string | null;
	} = $props();

	let input = $state('');
	const domain = $derived(playerDomain && fullHandle(playerDomain) ? playerDomain : null);
	const identifier = $derived(playerIdentifier(input, domain));
	const qualified = $derived(identifier.length <= 253 && fullHandle(identifier));
	const title = $derived(account ? 'Add an account' : 'Sign in');
	let pending: AbortController | undefined;
	let ready = $state(false);
	let starting = $state(false);
	let authError = $state('');
	let replaceRequired = $state(false);
	let canResume = $state(false);
	let replace = $state(false);

	// A native form submission would show the authorization JSON instead of opening the provider.
	const resume = $derived(canResume && !replace);
	const loginDisabled = $derived(!ready || starting || (replaceRequired && !replace && !resume));
	const signupDisabled = $derived(loginDisabled || resume);

	let field: HTMLInputElement;
	let composing = false;
	let searching = $state(false);
	let matches = $state.raw<Match[]>([]);
	let active = $state(-1);
	let waiting = $state(0);
	let failed = $state(false);
	let timer: ReturnType<typeof setTimeout> | undefined;
	let hints: AbortController | undefined;
	const prefix = $derived(handlePrefix(input));
	const choices = $derived(searching ? suggestions(prefix, domain, matches) : []);
	const current = $derived(choices[active]);

	function dismiss() {
		clearTimeout(timer);
		hints?.abort();
		matches = [];
		active = -1;
		waiting = 0;
		failed = false;
		searching = false;
	}

	function suggest() {
		dismiss();

		if (composing || !prefix || starting || document.activeElement !== field) return;
		searching = true;
		const query = prefix;

		const sources: Source[] =
			query.length >= 3 && !/\.test\.?$/.test(query) ? ['motet', 'bluesky'] : ['motet'];

		waiting = sources.length;
		timer = setTimeout(() => {
			hints = new AbortController();

			for (const source of sources) void lookup(source, query, hints.signal);
		}, 260);
	}

	async function lookup(source: Source, query: string, signal: AbortSignal) {
		try {
			const results = await searchHandles(source, query, signal);

			if (!signal.aborted) matches = [...matches, ...results];
		} catch {
			if (!signal.aborted) failed = true;
		} finally {
			if (!signal.aborted) waiting--;
		}
	}

	// OAuth resolves the visible handle anew. The DID only deduplicates results.
	function choose(handle: string) {
		dismiss();
		input = handle;
		field.focus();
	}

	// Closing the inline list on blur must not move a button between press and click.
	function keepFocus(event: MouseEvent) {
		if (searching && document.activeElement === field) event.preventDefault();
	}

	async function navigate(event: KeyboardEvent) {
		if (composing || event.isComposing) return;

		if (event.key === 'Escape' && searching) {
			event.preventDefault();
			dismiss();
		} else if (event.key === 'Enter' && current) {
			event.preventDefault();
			choose(current.handle);
		} else if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && prefix) {
			event.preventDefault();

			if (!searching) suggest();

			if (!choices.length || event.altKey) return;
			active =
				event.key === 'ArrowDown'
					? (active + 1) % choices.length
					: (active <= 0 ? choices.length : active) - 1;
			await tick();
			document.getElementById(`handle-option-${active}`)?.scrollIntoView({ block: 'nearest' });
		}
	}

	// The reader can return to Motet while the provider is still answering.
	function abandon() {
		dismiss();
		pending?.abort();
		starting = false;
		replace = false;
	}

	beforeNavigate(abandon);

	onMount(() => {
		ready = true;
		window.addEventListener('motet:changing-account', abandon);

		return () => {
			window.removeEventListener('motet:changing-account', abandon);
			abandon();
		};
	});

	async function startAuth(event: SubmitEvent, signup: boolean) {
		event.preventDefault();

		if (signup ? signupDisabled : loginDisabled) return;
		dismiss();
		pending = new AbortController();
		const { signal } = pending;
		starting = true;
		authError = '';

		const params = new SvelteURLSearchParams({ returnTo });

		if (!signup) params.set('identifier', identifier);

		if (account) params.set('add', 'true');
		else if (resume) params.set('resume', 'true');
		else if (replaceRequired && replace) params.set('replace', 'true');
		const headers = new Headers({ 'content-type': 'application/x-www-form-urlencoded' });

		if (account) headers.set('X-Motet-Account', account.did);

		try {
			const response = await fetch(signup ? '/oauth/sign-up' : '/oauth/sign-in', {
				method: 'POST',
				mode: 'same-origin',
				redirect: 'error',
				signal,
				headers,
				body: params
			});

			if (response.status === 409) {
				const conflict: { reason?: string } | null = await response.json().catch(() => null);

				if (signal.aborted) return;
				canResume = !account && conflict?.reason === 'resume';
				replaceRequired = canResume || (!account && conflict?.reason === 'replace');
				replace = false;

				if (conflict?.reason === 'limit') {
					authError =
						'This browser has reached the account limit. Sign out of one account to add another.';
				} else if (!replaceRequired) {
					authError = 'Your accounts changed. Reload this page before trying again.';
				}

				starting = false;

				return;
			}

			if (!response.ok) throw new Error('OAuth start failed');
			const result: { authorizeUrl: string } = await response.json();

			if (signal.aborted) return;
			const destination = new URL(result.authorizeUrl);

			if (destination.protocol !== 'https:' || destination.username || destination.password)
				throw new Error('Invalid authorization destination');
			window.location.assign(destination.href);
		} catch {
			if (signal.aborted) return;
			replace = false;
			authError = signup
				? 'Could not start account creation. Please try again.'
				: 'Could not start sign-in. Check your handle and try again.';
			starting = false;
		}
	}

	const pageRef = { world: 'motet' };
</script>

<svelte:window onpagehide={abandon} />

<svelte:head>
	<title>{title}</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-page__root m-page__root--ground_canvas">
	<main id="main-content" tabindex="-1" class="m-page__card">
		<h1 style="margin: 0; font: 600 26px/32px var(--font-ui)">{title}</h1>
		<noscript>Turn on JavaScript to sign in or create an account.</noscript>
		{#if replaceRequired}
			<p role="alert">
				{#if canResume}
					You signed out of Motet in every browser. Sign back in with the same account to keep the
					other accounts saved here, or remove them to use a different account.
				{:else}
					Your session expired. Signing in again removes the other saved accounts from this browser.
				{/if}
			</p>
			<label class="m-checkbox__root">
				<input
					class="m-checkbox__control"
					type="checkbox"
					bind:checked={replace}
					disabled={starting}
				/>
				<span class="m-checkbox__text"
					><span class="m-checkbox__label">Remove saved accounts when I sign in</span></span
				>
			</label>
		{/if}
		{#if !starting && (authError || (!replaceRequired && notice))}
			<p role="alert">{authError || notice}</p>
		{/if}
		<form
			action="/oauth/sign-in"
			method="POST"
			onsubmit={(event) => startAuth(event, false)}
			style="display: flex; flex-direction: column; gap: 16px"
		>
			<input type="hidden" name="returnTo" value={returnTo} />
			<div class="m-field__root">
				<label class="m-field__label" for="handle">Your handle</label>
				<span id="handle-source" class="m-field__help">Searches Motet and Bluesky as you type.</span
				>
				<div class="m-input__root" style="--control-h: 48px">
					<span class="m-input__addon" data-side="start" aria-hidden="true"
						><span class="m-icon" aria-hidden="true">alternate_email</span></span
					>
					<input
						class="m-input__control"
						id="handle"
						bind:this={field}
						value={input}
						role="combobox"
						aria-autocomplete="list"
						aria-expanded={choices.length > 0}
						aria-controls={choices.length ? 'handle-list' : undefined}
						aria-activedescendant={current ? `handle-option-${active}` : undefined}
						oninput={(event) => {
							input = event.currentTarget.value;
							suggest();
						}}
						oncompositionstart={() => {
							composing = true;
							dismiss();
						}}
						oncompositionend={() => {
							composing = false;
							suggest();
						}}
						onkeydown={navigate}
						onblur={dismiss}
						disabled={!ready || starting}
						name="identifier"
						type="text"
						placeholder={domain ? 'Your name or full handle' : 'you.example.com'}
						autocomplete="username"
						autocapitalize="none"
						spellcheck="false"
						aria-describedby="handle-source handle-help"
						required
						style="font-size: 16px"
					/>
				</div>
				{#if choices.length}
					<div id="handle-list" role="listbox" aria-label="Handles" class="m-listbox__root">
						{#each choices as choice, i (choice.handle)}
							<button
								class="m-listbox__option"
								id="handle-option-{i}"
								type="button"
								role="option"
								tabindex="-1"
								aria-selected={i === active}
								data-active={i === active || undefined}
								onmousedown={keepFocus}
								onclick={() => choose(choice.handle)}
							>
								<span class="m-icon" aria-hidden="true"
									>{choice.did ? 'person' : 'alternate_email'}</span
								>
								<span class="m-listbox__optionText">
									{#if choice.displayName}
										<bdi class="m-listbox__optionLabel">{choice.displayName}</bdi>
									{/if}
									<span class="m-listbox__optionLabel handle" dir="ltr"
										>@{#if choice.handle.startsWith(prefix)}<mark
												>{choice.handle.slice(0, prefix.length)}</mark
											>{choice.handle.slice(prefix.length)}{:else}{choice.handle}{/if}</span
									>
								</span>
								{#if !choice.did}<span class="m-listbox__optionDescription">Complete</span>{/if}
							</button>
						{/each}
					</div>
				{/if}
				<div class="m-field__help" id="handle-help" role="status">
					{#if qualified}
						<span>Continue as <strong>@{identifier}</strong></span>
					{:else if !searching && domain}
						Use your name on {domain} or a full handle.
					{:else if !searching}
						Enter your full handle, including the domain.
					{/if}
					{#if searching}
						<span class:m-visually-hidden={qualified || choices.length > 0}>
							{#if matches.length}{choices.length}
								{choices.length === 1 ? 'suggestion' : 'suggestions'}
							{:else if waiting}Searching…
							{:else if failed}Account search unavailable.
							{:else}No suggestions.{/if}
						</span>
					{/if}
				</div>
			</div>
			<button
				class="m-button m-button--variant_filled"
				type="submit"
				style="justify-content: center; min-height: 48px"
				onmousedown={keepFocus}
				disabled={loginDisabled}
				><span>{resume ? 'Sign in and keep accounts' : 'Continue'}</span><span
					class="m-icon"
					aria-hidden="true">arrow_forward</span
				></button
			>
		</form>

		{#if signupHost}
			<div
				style="display: flex; align-items: center; gap: 12px; color: var(--ink-muted); font-size: 13px"
			>
				<span style="flex: 1; height: 1px; background-color: var(--line)"></span>{domain
					? 'Have an invite code?'
					: 'New here?'}<span style="flex: 1; height: 1px; background-color: var(--line)"></span>
			</div>

			<form
				id="signup"
				action="/oauth/sign-up"
				method="POST"
				onsubmit={(event) => startAuth(event, true)}
			>
				<input type="hidden" name="returnTo" value={returnTo} />
				<button
					class="m-button m-button--variant_outline"
					onmousedown={keepFocus}
					disabled={signupDisabled}
					type="submit"
					style="justify-content: center; min-height: 44px; width: 100%"
					><span class="m-icon" aria-hidden="true">person_add</span>
					<span style="overflow-wrap: anywhere">Create an account at {signupHost}</span></button
				>
			</form>
		{/if}
		{#if account}
			<a
				class="m-button m-button--variant_text"
				onmousedown={keepFocus}
				href={resolve('/')}
				style="overflow-wrap: anywhere">Return as {accountLabel(account)}</a
			>
		{:else if notice || replaceRequired || authError}
			<a class="m-button m-button--variant_text" onmousedown={keepFocus} href={resolve('/')}
				>Back to Motet</a
			>
		{/if}
	</main>
</div>

<style>
	.m-page__root {
		box-sizing: border-box;
		display: flex;
		flex-direction: column;
		align-items: center;
		/* Anchor the field while the list opens, including above a phone keyboard. */
		padding: max(24px, 50svh - 260px) max(16px, env(safe-area-inset-right, 0px)) 48px
			max(16px, env(safe-area-inset-left, 0px));
	}
	@media (max-width: 480px) {
		.m-page__root {
			padding-top: 24px;
		}
		#handle-source {
			grid-column: 1 / -1;
		}
	}
	.m-field__root {
		grid-template-columns: 1fr auto;
		align-items: center;
		overflow-wrap: anywhere;
	}
	.m-input__root,
	#handle-help,
	.m-listbox__root {
		grid-column: 1 / -1;
	}
	#handle-help {
		min-height: 18px;
	}
	.m-listbox__root {
		min-width: 0;
		max-height: min(212px, 34svh);
		background: var(--surface);
		box-shadow: none;
		backdrop-filter: none;
	}
	.m-listbox__option {
		width: 100%;
		text-align: start;
		min-height: 44px;
	}
	.m-listbox__option:hover {
		background: var(--surface-quiet);
	}
	.handle {
		white-space: normal;
	}
</style>
