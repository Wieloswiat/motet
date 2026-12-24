<script lang="ts">
	import { worldLabel } from '#lib/motet/world-name.js';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { at_motet_pilot_openscene } from '@motet/lexicons';
	import { procedure } from '#lib/api.js';
	import CastPicker from '#lib/member-play/CastPicker.svelte';
	import { world } from '#lib/motet/world.js';
	import { isSceneKey } from '../records.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldParam = $derived(encodeURIComponent(data.world.did));
	let title = $state('');
	let picker = $state<CastPicker>();
	let cast = $state<string[]>([]);

	$effect(() => {
		const actor = data.session?.did;
		const destination = data.world.did;
		cast = actor && destination ? [actor] : [];
		title = '';
		pendingOp = null;
		submitting = false;
		opened = false;
		openedScene = null;
		message = '';
	});

	let submitting = $state(false);
	let message = $state('');
	let opened = $state(false);
	let openedScene = $state<string | null>(null);
	let pendingOp = $state<{ op: string; title: string; cast: string[] } | null>(null);
	const pageRef = { world: 'motet' };

	function samePayload(
		a: { title: string; cast: string[] },
		nextTitle: string,
		nextCast: string[]
	): boolean {
		return (
			a.title === nextTitle &&
			a.cast.length === nextCast.length &&
			a.cast.every((member, index) => member === nextCast[index])
		);
	}

	async function openScene(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (!data.session || submitting || opened) return;

		if (!picker?.includePlayer()) return;
		const sceneTitle = title.trim();

		if (!sceneTitle) {
			message = 'Enter a scene title.';

			return;
		}

		if (!pendingOp || !samePayload(pendingOp, sceneTitle, cast)) {
			pendingOp = { op: crypto.randomUUID(), title: sceneTitle, cast: [...cast] };
		}

		const currentOp = pendingOp;
		submitting = true;
		message = '';

		try {
			const result = await procedure<
				at_motet_pilot_openscene.OpenSceneInput,
				at_motet_pilot_openscene.OpenSceneOutput
			>(at_motet_pilot_openscene.OpenSceneNsid, {
				world: data.world.did,
				title: currentOp.title,
				cast: currentOp.cast.filter((did) => did !== data.session?.did),
				op: currentOp.op
			});

			if (pendingOp !== currentOp) return;
			opened = true;

			if (!isSceneKey(result.scene)) {
				message =
					'The scene was opened, but its address was invalid. Look for it in the scene list.';

				return;
			}

			openedScene = result.scene;
			await goto(
				resolve('/w/[world]/play/[scene]', {
					world: worldParam,
					scene: encodeURIComponent(openedScene)
				})
			);
		} catch (cause) {
			if (pendingOp !== currentOp) return;
			message = openedScene
				? 'The scene was opened, but navigation failed. Use the link below to open it.'
				: cause instanceof Error
					? `Could not open the scene: ${cause.message}`
					: 'Could not open the scene. Please try again.';

			if (!openedScene)
				message += ' Retry with the same details, or edit them to start a different scene.';
		} finally {
			if (pendingOp === currentOp) submitting = false;
		}
	}
</script>

<svelte:head>
	<title>Open a scene · Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page scene-form" id="main-content" tabindex="-1">
		<a
			class="m-button m-button--variant_text m-button--size_sm back-link"
			href={resolve('/w/[world]/play', { world: worldParam })}>Back to scenes</a
		>
		<header class="form-heading">
			<h1>Open a scene</h1>
			<p class="world-label">
				World: {worldLabel(data.world)}
			</p>
		</header>

		{#if data.session}
			{@const player = data.session}
			<form class="scene-card" onsubmit={openScene}>
				<div class="m-field__root">
					<label class="m-field__label" for="scene-title">Scene title</label>
					<div class="m-input__root">
						<input
							class="m-input__control"
							id="scene-title"
							bind:value={title}
							maxlength="1200"
							disabled={submitting || opened}
							required
						/>
					</div>
				</div>

				<section class="cast-section" aria-labelledby="cast-heading">
					<h2 id="cast-heading">Cast</h2>
					<p class="help-copy">
						Anyone can read the scene and cast list. Only World members in the cast can post.
					</p>
					{#key `${data.world.did}/${player.did}`}
						<CastPicker
							actor={player.did}
							bind:this={picker}
							bind:cast
							name={(did) => (did === player.did ? `@${player.handle}` : did)}
							disabled={submitting || opened}
						/>
					{/key}
				</section>

				{#if message}
					<div
						class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
						role="alert"
					>
						<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
						<div class="m-alert__content">
							<div class="m-alert__description">{message}</div>
						</div>
					</div>
				{/if}
				{#if openedScene}
					<a
						class="m-button m-button--variant_tonal"
						href={resolve('/w/[world]/play/[scene]', {
							world: worldParam,
							scene: encodeURIComponent(openedScene)
						})}>Go to scene</a
					>
				{/if}
				<div class="form-actions">
					<button
						type="submit"
						class="m-button m-button--variant_filled"
						disabled={submitting || opened}
					>
						{submitting ? 'Opening scene…' : 'Open scene'}
					</button>
				</div>
			</form>
		{:else}
			<section class="scene-card">
				<p class="help-copy">Sign in to open a scene.</p>
				<div class="form-actions">
					<a
						class="m-button m-button--variant_filled"
						href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}>Sign in</a
					>
				</div>
			</section>
		{/if}
	</main>
</div>

<style>
	.scene-form {
		max-width: 720px;
		padding-top: 28px;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	.back-link {
		justify-self: start;
		margin-inline-start: -12px;
	}
	.form-heading h1 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight, 600);
		font-size: calc(32px * var(--display-adjust, 1));
		line-height: 1.15;
		color: var(--ink);
	}
	.world-label,
	.help-copy {
		margin: 4px 0 0;
		font-size: 14px;
		color: var(--ink-muted);
		overflow-wrap: anywhere;
	}
	.scene-card {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
		padding: 24px;
		background-color: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-xl);
		corner-shape: var(--corner-shape);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.cast-section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	.cast-section h2 {
		margin: 0;
		font: 600 18px/24px var(--font-ui);
		color: var(--ink);
	}
	.form-actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
	}
</style>
