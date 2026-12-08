<script lang="ts">
	import { world } from '#lib/motet/world.js';

	let { returnTo, signupHost }: { returnTo: string; signupHost: string | null } = $props();
	let identifier = $state('');
	let starting = $state(false);
	let authError = $state('');

	async function startAuth(event: SubmitEvent, signup: boolean) {
		event.preventDefault();

		if (starting) return;
		starting = true;
		authError = '';

		const params = signup
			? new URLSearchParams({ returnTo })
			: new URLSearchParams({ returnTo, identifier });

		try {
			const response = await fetch(signup ? '/oauth/sign-up' : '/oauth/sign-in', {
				method: 'POST',
				headers: { 'content-type': 'application/x-www-form-urlencoded' },
				body: params
			});

			if (!response.ok) throw new Error('OAuth start failed');
			const result: { authorizeUrl: string } = await response.json();
			const destination = new URL(result.authorizeUrl);

			if (destination.protocol !== 'https:' || destination.username || destination.password)
				throw new Error('Invalid authorization destination');
			window.location.assign(destination.href);
		} catch {
			authError = signup
				? 'Could not start account creation. Please try again.'
				: 'Could not start sign-in. Check your handle and try again.';
			starting = false;
		}
	}

	const pageRef = { world: 'motet' };
</script>

<svelte:head>
	<title>Sign in</title>
</svelte:head>

<div
	{@attach world(pageRef)}
	class="m-page__root m-page__root--ground_canvas"
	style="box-sizing: border-box; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 24px; padding: 48px max(16px, env(safe-area-inset-right, 0px)) 48px max(16px, env(safe-area-inset-left, 0px))"
>
	<main id="main-content" tabindex="-1" class="m-page__card">
		<h1 style="margin: 0; font: 600 26px/32px var(--font-ui)">Sign in</h1>
		<form
			action="/oauth/sign-in"
			method="POST"
			onsubmit={(event) => startAuth(event, false)}
			style="display: flex; flex-direction: column; gap: 16px"
		>
			<input type="hidden" name="returnTo" value={returnTo} />
			<div class="m-field__root">
				<label class="m-field__label" for="handle">Your handle</label>
				<div class="m-input__root" style="--control-h: 48px">
					<span class="m-input__addon" data-side="start" aria-hidden="true"
						><span class="m-icon" aria-hidden="true">alternate_email</span></span
					>
					<input
						class="m-input__control"
						id="handle"
						bind:value={identifier}
						name="identifier"
						type="text"
						placeholder="you.example.com"
						autocomplete="username"
						autocapitalize="none"
						spellcheck="false"
						aria-describedby="handle-help"
						required
						style="font-size: 16px"
					/>
				</div>
				<div class="m-field__help" id="handle-help">
					Use the handle from your AT Protocol account.
				</div>
			</div>
			<button
				class="m-button m-button--variant_filled"
				type="submit"
				style="justify-content: center; min-height: 48px"
				disabled={starting}
				><span>Continue</span><span class="m-icon" aria-hidden="true">arrow_forward</span></button
			>
		</form>

		{#if signupHost}
			<div
				style="display: flex; align-items: center; gap: 12px; color: var(--ink-muted); font-size: 13px"
			>
				<span style="flex: 1; height: 1px; background-color: var(--line)"></span>New here?<span
					style="flex: 1; height: 1px; background-color: var(--line)"
				></span>
			</div>

			<form action="/oauth/sign-up" method="POST" onsubmit={(event) => startAuth(event, true)}>
				<input type="hidden" name="returnTo" value={returnTo} />
				<button
					class="m-button m-button--variant_outline"
					disabled={starting}
					type="submit"
					style="justify-content: center; min-height: 44px; width: 100%"
					><span class="m-icon" aria-hidden="true">person_add</span>
					<span style="overflow-wrap: anywhere">Create an account at {signupHost}</span></button
				>
			</form>
		{/if}
		{#if authError}
			<p role="alert">{authError}</p>
		{/if}
	</main>
</div>
