<script lang="ts">
	import { resolve } from '$app/paths';
	import SignIn from '#lib/screens/SignIn.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

{#if data.sessionUnavailable}
	<main class="m-page__main" id="main-content" tabindex="-1">
		<h1>Check your account</h1>
		<p>Before you continue, Motet needs to check whether you’re already signed in.</p>
		<a
			class="m-button m-button--variant_filled"
			href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}
			data-sveltekit-reload>Check again</a
		>
	</main>
{:else}
	{#key data.session?.did}
		<SignIn
			returnTo={data.returnTo}
			signupHost={data.signupHost}
			playerDomain={data.playerDomain}
			account={data.session}
			notice={data.notice}
		/>
	{/key}
{/if}
