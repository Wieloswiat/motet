<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import MentionPicker from '#lib/mentions/MentionPicker.svelte';
	import type { Filters } from '#lib/moderation/api.js';
	import Attachments from '#lib/post-images/Attachments.svelte';
	import SceneTools from '#lib/scene-tools/SceneTools.svelte';
	import { sceneChoices } from '#lib/scene-tools/choices.svelte.js';
	import PlayerNotes from '#lib/notes/PlayerNotes.svelte';
	import ReferenceDrawer from '#lib/writing-reference/ReferenceDrawer.svelte';
	import { quotePrefix } from '#lib/member-play/prose/format.js';
	import WordCount from '#lib/components/WordCount.svelte';
	import RollPicker from '#lib/components/RollPicker.svelte';
	import { notation, rollRequest, type RollRequest } from '#lib/components/dice.js';
	import ProsePreview from '#lib/components/ProsePreview.svelte';
	import Inline from '#lib/links/Inline.svelte';
	import { insertionIssue, reference } from '#lib/links/inline.js';
	import { hasLinkSyntax, postParts, postText } from './ScenePost.svelte';
	import ReferencePicker from '#lib/links/ReferencePicker.svelte';
	import type { LinkTarget } from '#lib/links/targets.js';
	import { resolve } from '$app/paths';
	import { guardProse, composerKeydown } from '#lib/member-play/leave.js';
	import { onDestroy, onMount, tick, untrack } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import {
		at_motet_pilot_auth_getsession as getSession,
		at_motet_pilot_getcharacter as getCharacter,
		at_motet_pilot_listcharacters as listCharacters,
		type at_motet_pilot_createpost
	} from '@motet/lexicons';
	import { query, XrpcError } from '#lib/api.js';
	import { cardMatches } from '../../../../characters/card.js';
	import { portraitUrl } from '../../../../characters/portrait.js';
	import CharacterMark from '../../../../characters/CharacterMark.svelte';
	import { nextTid } from '#lib/tid.js';
	import {
		changeDraft,
		draftKey,
		DraftConflict,
		DraftLimit,
		UnreadableDraft,
		ownCharacter,
		readDraft,
		type Destination,
		type Draft,
		type Reply,
		validReply,
		type SavedDraft
	} from './public-draft.js';

	import { characterLabel, type CastCharacter } from '../records.js';
	import type { Place } from '../reading.js';
	import { byteLength } from '#lib/text.js';

	type Props = Destination & {
		player?: string;
		opening?: string;
		requestedCharacter?: string;
		castPending?: boolean;
		managementOnly?: boolean;
		exactPublicEdits?: boolean;
		mentionCast?: string[];
		mentionName?: (did: string) => string;
		filters?: Filters;
		characters?: CastCharacter[];
		placeOf?: (target: Reply) => Place | undefined;
		blocked: boolean;
		closed: boolean;
		archived?: boolean;
		onpost: (
			post: at_motet_pilot_createpost.CreatePostInput,
			onadmitted: () => void,
			onunsent: (character?: boolean) => void,
			ondenied: () => void
		) => Promise<void>;
	};

	let {
		author,
		world,
		scene,
		blocked,
		closed,
		archived = false,
		onpost,
		player,
		placeOf,
		opening,
		characters: cast = [],
		castPending = false,
		managementOnly = false,
		exactPublicEdits = false,
		mentionCast,
		mentionName,
		filters,
		requestedCharacter
	}: Props = $props();

	const destination = $derived({ author, world, scene });
	const original = untrack(() => destination);

	const moved = $derived(
		author !== original.author || world !== original.world || scene !== original.scene
	);

	const prefs = localPreferences();
	let body = $state(untrack(() => opening ?? ''));
	let tooLong = $derived(byteLength(body) > 65_536);
	let register = $state('in-character');
	let reply = $state.raw<Reply>();
	const parent = $derived(reply && placeOf?.(reply));
	let editor = $state<HTMLTextAreaElement>();
	let panel = $state<HTMLDialogElement>();
	let notes = $state<PlayerNotes>();
	let shortcut = $state<HTMLButtonElement>();
	let expanded = $state(false);
	let folded = $state(false);
	let below = $state(false);

	let insertion = $state.raw<{
		start: number;
		end: number;
		source: string;
		initial: 'people' | 'lore';
	}>();

	let preview = $state(false);

	const linkedProse = $derived(hasLinkSyntax(body));

	const tools = [
		{ label: 'Bold', icon: 'format_bold', mark: '*' },
		{ label: 'Italic', icon: 'format_italic', mark: '_' },
		{ label: 'Quote selection', icon: 'format_quote', mark: '“' }
	];

	// A failed return link must not silently switch to narration.
	const pendingSpeaker = 'choose';

	const assigned = $derived(
		cast.filter((role) => role.author === author && ownCharacter(author, role.uri))
	);

	const first = $derived(assigned.find((role) => role.name)?.uri);
	let speaker = $state(untrack(() => (requestedCharacter ? pendingSpeaker : (first ?? ''))));
	let roll = $state<RollRequest>();
	const inCharacter = $derived(register === 'in-character');
	let sceneTools = $state<SceneTools>();

	const choices = sceneChoices(
		() => inCharacter,
		() => (speaker = ''),
		() => (roll = undefined)
	);

	const npc = $derived(choices.npc);
	const role = $derived(assigned.find((item) => item.uri === speaker));

	const needsSpeaker = $derived(
		inCharacter && !npc && (speaker === pendingSpeaker || (assigned.length > 0 && !role?.name))
	);

	// A cast change can block publishing, but shouldn't prevent saving the original speaker.
	const pendingLink = $derived(inCharacter && speaker === pendingSpeaker);

	const character = $derived(
		inCharacter && !npc && speaker && speaker !== pendingSpeaker ? speaker : undefined
	);

	let characters = $state.raw<listCharacters.Card[]>();
	let retained = $state.raw<listCharacters.Card>();
	let linked = $state.raw<listCharacters.Card>();

	const options = $derived.by(() => {
		// Paging must not change who is speaking or lose the return link's choice.
		const cards = new SvelteMap<string, listCharacters.Card>();

		if (linked) cards.set(linked.uri, linked);

		if (retained) cards.set(retained.uri, retained);

		for (const card of characters ?? []) cards.set(card.uri, card);

		return cards;
	});

	const selected = $derived(speaker ? options.get(speaker) : undefined);

	const byline = $derived(
		character
			? role
				? characterLabel(role)
				: (selected?.name ?? `Character · ${character.split('/').at(-1)}`)
			: (player ?? author)
	);

	const prompt = $derived(
		!inCharacter
			? 'Talk to the table…'
			: npc || character
				? `Write as ${npc?.name ?? byline}…`
				: 'Write a post…'
	);

	let cursor = $state<string>();
	let laterPage = $state(false);
	let saved = $state.raw<SavedDraft | null>(null);
	let unreadable = $state.raw<UnreadableDraft | null>(null);
	let available = $state(false);
	let notice = $state('');
	let action = $state('');
	let busy = $derived(!!action);
	const linkLocked = $derived(blocked || busy || closed || folded);
	let unsaved = $derived(hasText() && !matches(saved?.draft));
	let images = $state.raw<at_motet_pilot_createpost.CreatePostInput['images']>();
	let imageBusy = $state(false);
	let mentions = $state.raw<string[]>([]);
	let suspended = $state(false);
	const canChoose = $derived(exactPublicEdits === true && !closed && !suspended && !moved);
	const toolsEnabled = $derived(opening === undefined && !castPending && !suspended && !moved);

	$effect.pre(() => {
		if (closed || !toolsEnabled) choices.clear(true);
	});

	const nameLink = $derived(
		canChoose
			? 'Link a name · Mention a player or character without an alert'
			: 'Mention a player or character'
	);

	// Every edit replaces a selected object. Track its identity, not a second
	// copy of the choices that would survive when a picker clears them.
	const selection = $derived.by(() => {
		const count = (images?.length ?? 0) + mentions.length;
		const { npc, prompt } = choices;

		return count || npc || prompt ? { count } : undefined;
	});

	let attempt = $state.raw<{ draft: Draft; selection?: { count: number } }>();
	let unsentOp = $state('');
	let unsentCharacter = $state(false);
	let replaced = $state.raw<Draft>();

	const plainDraft = $derived.by(() => {
		if (saved && matches(saved.draft)) return saved.draft;

		if (attempt && !attempt.selection && matches(attempt.draft)) return attempt.draft;

		return replaced && matches(replaced) ? replaced : undefined;
	});

	const currentDraft = $derived.by(() => {
		if (!selection) return plainDraft;

		if (attempt?.selection === selection && matches(attempt.draft)) return attempt.draft;
	});

	const ended = $derived(currentDraft?.op === unsentOp ? currentDraft : undefined);

	const uncertain = $derived(
		!!attempt && !!(attempt.selection || selection) && attempt.draft.op !== unsentOp
	);

	const changed = $derived(uncertain && currentDraft !== attempt?.draft);
	let removed = $state(false);
	let previousCount = 0;

	// A cast, account or safety change can remove a choice without the writer noticing.
	$effect.pre(() => {
		const count = selection?.count ?? 0;

		if (count < previousCount) removed = true;
		previousCount = count;
	});

	$effect.pre(() => {
		if (!canChoose && selection?.count) {
			images = undefined;
			mentions = [];
		}
	});

	const postBlocked = $derived(
		blocked ||
			closed ||
			castPending ||
			suspended ||
			needsSpeaker ||
			tooLong ||
			!!insertion ||
			imageBusy ||
			removed ||
			choices.removed ||
			changed ||
			moved ||
			sceneTools?.isBusy() ||
			(!!selection?.count && !canChoose)
	);

	const controller = new AbortController();
	const { signal } = controller;

	// A cast edit can arrive while a player writes. Only default an untouched editor.
	$effect(() => {
		if (body || busy || npc || requestedCharacter || role?.name) return;

		if (first) speaker = first;
		else if (!assigned.length && !selected) speaker = '';
	});

	export function hasText(): boolean {
		return !!body.trim();
	}

	$effect(() => {
		const current = panel;

		if (!current) return;

		const observer = new IntersectionObserver(([entry]) => {
			below = !entry.isIntersecting && entry.boundingClientRect.top > 0;
		});

		observer.observe(current);

		return () => observer.disconnect();
	});

	async function openEditor() {
		folded = false;
		await tick();
		editor?.focus({ preventScroll: true });
		panel?.scrollIntoView({ block: 'center' });
	}

	function expand() {
		if (!panel) return;
		panel.close();
		expanded = !expanded;

		if (expanded) panel.showModal();
		else panel.show();
		editor?.focus({ preventScroll: true });
	}

	// Only submitting an opening post ends the whole editor. An archive or
	// cast change can close posting while the player still needs their notes.
	const showPanel = $derived(!moved && !(opening !== undefined && closed && blocked));
	const notesArchived = $derived(archived || (opening !== undefined && closed));

	$effect(() => {
		if (closed && expanded) expand();
	});

	export function canLeaveNotes(): boolean {
		return !notes || notes.canLeave();
	}

	function fold() {
		if (!canLeaveNotes()) return;

		if (expanded) expand();
		folded = true;
		void tick().then(() => shortcut?.focus());
	}

	$effect(() => {
		if (linkLocked) insertion = undefined;
	});

	function chooseReference(initial: 'people' | 'lore') {
		if (linkLocked || !editor) return;
		const { selectionStart: start, selectionEnd: end } = editor;
		preview = false;
		// Search only what the writer enters in the picker, never the selected prose.
		insertion = { start, end, source: editor.value, initial };
	}

	function cancelReference() {
		insertion = undefined;
		editor?.focus();
	}

	function insertReference(target: LinkTarget, label: string) {
		if (!insertion || !editor || linkLocked) return;
		const { start, end, source } = insertion;
		const link = reference(start === end ? label : source.slice(start, end), target);

		// Consume a standalone mention trigger, not an @ inside a word or address.
		const mention =
			start === end && source[start - 1] === '@' && (start === 1 || /\s/.test(source[start - 2]));

		const from = mention ? start - 1 : start;

		if (source !== editor.value) notice = 'The text changed. Choose the link again.';
		else if (!link)
			notice = 'Select a short name on one line, or place the cursor without selecting.';
		else {
			const next = source.slice(0, from) + link + source.slice(end);

			notice =
				byteLength(next) > 65_536
					? 'Not enough room for the link. Your text is unchanged.'
					: insertionIssue(postParts(source, register), postParts(next, register), link, true);

			if (!notice) {
				editor.setRangeText(link, from, end, 'end');
				body = editor.value;
			}
		}

		cancelReference();
	}

	function format(mark: string) {
		if (!editor || busy || closed) return;
		const { selectionStart: start, selectionEnd: end } = editor;
		const closing = mark === '“' ? '”' : mark;

		if (byteLength(body + mark + closing) > 65_536) {
			notice = 'Not enough room for formatting. Your text is unchanged.';

			return;
		}

		notice = '';
		editor.setRangeText(mark + body.slice(start, end) + closing, start, end);
		body = editor.value;
		editor.focus();
		editor.setSelectionRange(start + 1, end + 1);
	}

	function keydown(event: KeyboardEvent) {
		if (event.isComposing || event.repeat) return;

		if (event.key === 'Escape') {
			event.preventDefault();

			if (expanded) expand();
			else fold();

			return;
		}

		const key = event.key.toLowerCase();

		if ((event.ctrlKey || event.metaKey) && !event.altKey && ['b', 'i', 'k'].includes(key)) {
			event.preventDefault();

			if (key === 'k') chooseReference('people');
			else format(key === 'b' ? '*' : '_');

			return;
		}

		composerKeydown(event);
	}

	function addQuote(text: string, keepSelection = false) {
		// Insert a literal excerpt, not another player's executable Typst.
		const prefix = quotePrefix(text).replace(/([\\/#*_`$@<>[\]~])/gu, '\\$1');
		const start = keepSelection && editor ? editor.selectionStart : 0;
		const end = keepSelection && editor ? editor.selectionEnd : 0;

		if (!prefix || byteLength(prefix + body) > 65_536) {
			notice = prefix
				? 'Not enough room for the quote. Your text is unchanged.'
				: 'No text to quote.';

			return false;
		}

		body = prefix + body;
		notice = '';
		void tick().then(() => editor?.setSelectionRange(start + prefix.length, end + prefix.length));

		return true;
	}

	export function answer({ uri, cid }: Reply, quote?: string) {
		if (closed || busy || blocked) return;
		const target = { uri, cid };
		void openEditor();

		if (!validReply(target)) {
			notice = 'This post could not be linked.';

			return;
		}

		if (quote !== undefined && !addQuote(quote)) return;

		reply = target;
		notice = '';
	}

	function matches(draft?: Draft): boolean {
		return (
			draft?.body === body &&
			draft.register === register &&
			draft.character === character &&
			draft.reply?.uri === reply?.uri &&
			draft.reply?.cid === reply?.cid &&
			!!draft.roll === !!roll &&
			draft.roll?.count === roll?.count &&
			draft.roll?.sides === roll?.sides &&
			draft.roll?.modifier === roll?.modifier
		);
	}

	function clearIfUnchanged(draft: Draft): void {
		if (!matches(draft)) return;
		body = '';
		roll = undefined;
		reply = undefined;

		previousCount = 0;
		removed = false;
		choices.clear();
		sceneTools?.reset();
		images = undefined;
		mentions = [];

		if (expanded) expand();
	}

	function snapshot(previous?: Draft): Draft {
		if (previous) return previous;

		const request = roll && rollRequest(roll);

		if (request === null) throw new Error('Invalid dice request.');

		return { op: nextTid(), body, register, character, reply, roll: request };
	}

	function checkStorage(): void {
		try {
			const raw = localStorage.getItem(draftKey(destination));
			available = raw !== null;

			if (unreadable && unreadable.raw !== raw) {
				unreadable = null;
				notice = '';
			}

			if (saved && saved.raw !== raw) {
				// Another tab may have posted a replacement while we were editing a different lane.
				replaced = saved.draft;
				saved = null;
				notice = 'The saved copy changed in another tab. Your editor is unchanged.';
			}
		} catch {
			notice = 'Draft storage is unavailable in this browser.';
		}
	}

	guardProse(() => unsaved || !!selection || imageBusy || uncertain);

	let accountVersion = 0;

	function suspend() {
		accountVersion++;
		insertion = undefined;
		suspended = true;
	}

	onMount(() => {
		const leave = onAccountLeave(suspend);
		window.addEventListener('motet:changing-account', suspend, { signal });

		const unsubscribe = subscribeAccounts(([current]) => {
			if (current?.did !== author) suspend();
			else suspended = false;
		});

		checkStorage();

		if (requestedCharacter && !closed) {
			if (!assigned.length) chooseFromLink(requestedCharacter);
			else if (
				!available &&
				!body &&
				assigned.some((item) => item.uri === requestedCharacter && item.name)
			)
				speaker = requestedCharacter;
		}

		return () => {
			unsubscribe();
			leave();
		};
	});

	onDestroy(() => controller.abort());

	const boundedFetch: typeof fetch = (input, init) =>
		fetch(input, {
			...init,
			mode: 'same-origin',
			cache: 'no-store',
			redirect: 'error',
			headers: { accept: 'application/json', 'X-Motet-Account': author },
			signal: AbortSignal.any([signal, AbortSignal.timeout(5000)])
		});

	// A different tab can sign in as another writer while this editor is open.
	async function run(name: string, perform: () => Promise<void> | void): Promise<void> {
		if (busy || blocked || moved) return;

		action = name;
		notice = '';
		let checked = false;
		const version = accountVersion;

		try {
			const session = await query<getSession.GetSessionOutput>(
				boundedFetch,
				getSession.GetSessionNsid
			);

			if (signal.aborted || moved) return;

			if (version !== accountVersion || session.did !== author) {
				if (version === accountVersion) window.dispatchEvent(new Event('motet:stale-account'));
				notice = 'Your account changed. Copy any unsaved text, then reload this scene.';

				return;
			}

			checked = true;
			await perform();
		} catch (error) {
			if (signal.aborted || moved || version !== accountVersion) return;

			if (
				error instanceof XrpcError &&
				(error.status === 401 || (!checked && error.status === 403))
			)
				window.dispatchEvent(new Event('motet:stale-account'));

			if (!checked) {
				notice = 'Could not verify your account. Check your connection and sign-in.';
			} else if (error instanceof DraftLimit)
				notice = 'Draft not saved. Discard a saved copy in another scene to make room.';
			else if (error instanceof UnreadableDraft) {
				saved = null;
				unreadable = error;
				notice = 'This draft cannot be read. You can discard the saved copy to free this space.';
			} else if (error instanceof DraftConflict) {
				checkStorage();
				notice = 'The saved copy changed in another tab. Your editor is unchanged.';
			} else notice = `Could not ${name}. Your text has not been replaced.`;
		} finally {
			action = '';
		}
	}

	async function currentCard(uri: string) {
		if (!ownCharacter(author, uri)) throw new Error('Invalid character.');
		const rkey = uri.slice(uri.lastIndexOf('/') + 1);
		const version = accountVersion;

		const card = await query<getCharacter.GetCharacterOutput>(
			boundedFetch,
			getCharacter.GetCharacterNsid,
			{ rkey }
		);

		if (signal.aborted || version !== accountVersion || !cardMatches(card, author, rkey))
			throw new Error('Unexpected character.');

		return card;
	}

	function chooseFromLink(uri: string) {
		void run('load this character', async () => {
			const card = await currentCard(uri);

			if (closed) return;
			linked = card;

			// A link must not resume a saved draft or choose its speaker.
			if (!available && !body && speaker === pendingSpeaker) speaker = card.uri;
		});
	}

	function loadCharacters(next?: string): void {
		void run('load characters', async () => {
			const version = accountVersion;

			const result = await query<listCharacters.ListCharactersOutput>(
				boundedFetch,
				listCharacters.ListCharactersNsid,
				{ cursor: next }
			);

			if (signal.aborted || version !== accountVersion) return;

			if (
				result.characters.some(
					(card) => !ownCharacter(author, card.uri) || !cardMatches(card, author, card.rkey)
				)
			)
				throw new Error('Character owner mismatch.');

			retained = selected;
			characters = result.characters;
			cursor = result.cursor;
			laterPage = next !== undefined;
		});
	}

	function resume(): void {
		void run('resume the draft', async () => {
			if (body || selection || imageBusy) return;

			const copy = readDraft(destination);

			if (!copy) throw new DraftConflict();

			saved = copy;
			unreadable = null;
			notice =
				'Draft loaded without images, mentions, NPCs or requested rolls. Check the scene before posting again.';
			body = copy.draft.body;
			register = copy.draft.register;
			speaker = copy.draft.character ?? '';
			reply = copy.draft.reply;
			roll = copy.draft.roll && { ...copy.draft.roll };

			if (speaker && !closed && !selected && !assigned.length) {
				try {
					retained = await currentCard(speaker);
				} catch (error) {
					if (error instanceof XrpcError && error.status === 401) throw error;
					// The same operation may already have succeeded before the card disappeared.
					notice = 'Could not load the saved character. The draft keeps its original speaker.';
				}
			}
		});
	}

	function save(): void {
		void run('save the draft', async () => {
			if (!prefs.current.saveDrafts || pendingLink) return;
			saved = await changeDraft(destination, saved, snapshot(plainDraft), signal);
			available = true;
		});
	}

	async function discard(): Promise<void> {
		const expected = saved ?? unreadable;

		if (!expected) return;

		await changeDraft(destination, expected, null, signal);

		// Losing cast access can leave newer, unsaved prose in the read-only editor.
		if (closed && saved) clearIfUnchanged(saved.draft);

		saved = null;
		unreadable = null;
		available = false;
	}

	function discardCopy(): void {
		if ((closed || unreadable) && !window.confirm('Permanently discard this saved draft?')) return;
		void run('discard the saved draft', discard);
	}

	function prepare(): void {
		const expected = saved;
		void run('prepare another attempt', async () => {
			if (closed || !ended || ended.op === replaced?.op || removed || changed) return;

			// Only a resumed copy needs a key before dispatch to survive a lost reply.
			if (expected?.draft.op === ended.op)
				saved = await changeDraft(destination, expected, { ...ended, op: nextTid() }, signal);

			attempt = undefined;
			unsentOp = '';
		});
	}

	function post(event: SubmitEvent): void {
		event.preventDefault();

		if (postBlocked || ended || document.hidden) return;

		// Sending an opening post removes this composer, even before admission.
		if (opening !== undefined && !canLeaveNotes()) return;

		if (!hasText()) {
			notice = 'Write something before posting.';

			return;
		}

		const reviewed = selection;
		const version = accountVersion;
		void run('post', async () => {
			if (postBlocked || ended || document.hidden || selection !== reviewed) return;

			// The admission status is outside the modal.
			if (expanded) expand();

			// A text draft cannot retry a post with extra choices under its own key.
			const sent = snapshot(currentDraft);
			const copy = saved && matches(saved.draft) ? saved : undefined;
			const submitted = { draft: sent, selection };
			attempt = submitted;
			let cleanup: Promise<void> | undefined;

			function current() {
				return attempt === submitted && !signal.aborted && !moved && version === accountVersion;
			}

			function admitted() {
				if (!current()) return;

				attempt = undefined;

				if (replaced?.op === sent.op) replaced = undefined;

				if (selection !== reviewed) {
					notice = 'Your post was admitted. Check this text before using it again.';

					return;
				}

				clearIfUnchanged(sent);

				if (copy && copy === saved) {
					cleanup = discard().catch(() => {
						checkStorage();
						notice = 'Your post was admitted. Check the saved draft before using it again.';
					});
				}
			}

			const post = {
				...destination,
				...sent,
				...choices.forPost(),
				...(images && { images }),
				...(mentions.length > 0 && { mentions })
			};

			function denied() {
				if (!current()) return;
				choices.clear(true);
				sceneTools?.reset();
			}

			await onpost(
				post,
				admitted,
				(characterChanged) => {
					if (!current()) return;
					unsentOp = sent.op;
					unsentCharacter = !!characterChanged;
				},
				denied
			);
			await cleanup;
		});
	}
</script>

<svelte:window
	onstorage={(event) => {
		if (!event.key || event.key === draftKey(destination)) checkStorage();
	}}
/>

{#snippet face()}
	{#if character && (role || selected)}
		<span class="m-avatar m-avatar--kind_character m-avatar--size_sm portrait" aria-hidden="true">
			<CharacterMark name={byline} src={portraitUrl(author, selected)} />
		</span>
	{:else}
		<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
			>{Array.from((player ?? author).replace(/^@/, ''))[0]?.toUpperCase()}</span
		>
	{/if}
{/snippet}

{#snippet discardButton()}
	{#if saved || unreadable}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			disabled={blocked || busy}
			onclick={discardCopy}>Discard saved copy</button
		>
	{/if}
{/snippet}

{#snippet sceneActions()}
	{#if toolsEnabled}
		<SceneTools
			bind:this={sceneTools}
			actor={author}
			{world}
			{scene}
			{filters}
			playerName={mentionName}
			{managementOnly}
			ic={inCharacter}
			{npc}
			prompt={choices.prompt}
			onnpc={choices.onnpc}
			onprompt={choices.onprompt}
			disabled={blocked || busy || (folded && !managementOnly) || !!insertion}
		/>
	{/if}
{/snippet}

{#if moved}
	<p role="status">Reopen the scene to write here.</p>
{:else if closed}
	{#if managementOnly}{@render sceneActions()}{/if}
	{#if body}
		<pre class="closed-draft">{body}</pre>
		{#if roll}<p class="m-field__help">Requested roll: {notation(roll)}</p>{/if}
	{:else if available && !unreadable}
		<button
			type="button"
			class="m-button m-button--variant_outline m-button--size_sm"
			disabled={blocked || busy}
			onclick={resume}>View saved draft</button
		>
	{/if}
	{@render discardButton()}
{:else}
	{#if (folded || below) && !expanded}
		<div class="dock-bar">
			<button class="dock-write" type="button" bind:this={shortcut} onclick={openEditor}>
				{@render face()}
				<span>{body ? 'Continue writing' : available ? 'Open draft controls' : prompt}</span>
				<span class="m-icon" aria-hidden="true">edit_note</span>
			</button>
		</div>
	{/if}
{/if}
<dialog
	bind:this={panel}
	open={showPanel}
	aria-label={closed ? 'Personal notes' : 'Public composer'}
	class:folded
	oncancel={(event) => {
		event.preventDefault();
		if (insertion) cancelReference();
		else if (expanded) expand();
	}}
>
	{#if !moved && !closed}
		<form
			class={`m-composer__root m-marked live-composer ${register === 'out-of-character' ? 'live-composer--ooc' : ''}`}
			autocomplete="off"
			onsubmit={post}
		>
			<div class="m-composer__head composer-head">
				<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
				<div class="m-composer__audience">
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label={expanded ? 'Close full editor' : 'Full editor'}
						title={expanded ? 'Close full editor' : 'Full editor'}
						onclick={expand}
						><span class="m-icon" aria-hidden="true"
							>{expanded ? 'close_fullscreen' : 'open_in_full'}</span
						></button
					>
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label="Put the composer away"
						title="Put the composer away"
						onclick={fold}><span class="m-icon" aria-hidden="true">expand_more</span></button
					>
				</div>
				<label class="m-visually-hidden" for="post-register">Posting as</label>
				<select
					id="post-register"
					class="m-field__control register-select"
					bind:value={register}
					disabled={busy || suspended}
				>
					<option value="in-character">In character</option>
					<option value="out-of-character">Out of character</option>
				</select>
				{#if npc}
					<bdi class="m-composer__speakerName">NPC · {npc.name}</bdi>
					<span class="m-meta">by <bdi>{player ?? author}</bdi></span>
				{:else if inCharacter}
					{#if assigned.length || options.size || speaker}
						<label class="m-composer__speaker picker">
							{@render face()}
							<select
								class="m-composer__speakerName"
								bind:value={speaker}
								disabled={busy || suspended}
								aria-label="Character"
							>
								{#if speaker === pendingSpeaker}<option value={pendingSpeaker} disabled
										>Choose speaker</option
									>{/if}
								{#if assigned.length}
									{#if !speaker}<option value="" disabled>Choose speaker</option>{/if}
									{#if character && !role}<option value={character} disabled
											>{byline} · Not in cast</option
										>{/if}
									{#each assigned as item (item.uri)}
										<option value={item.uri} disabled={!item.name}>{characterLabel(item)}</option>
									{/each}
								{:else}
									<option value="">Narrate · No character</option>
									{#if character && !selected}<option value={character}>{byline}</option>{/if}
									{#each options.values() as card (card.uri)}
										<option value={card.uri}>{card.name}</option>
									{/each}
								{/if}
							</select>
						</label>
					{:else}
						<span class="m-composer__speakerName">Narrate</span>
					{/if}
					{#if !assigned.length}
						{#if laterPage}
							<button
								type="button"
								class="m-button m-button--variant_text m-button--size_sm"
								disabled={blocked || busy}
								onclick={() => loadCharacters()}>First page</button
							>
						{/if}
						{#if !characters || cursor}
							<button
								type="button"
								class="m-button m-button--variant_text m-button--size_sm"
								disabled={blocked || busy}
								onclick={() => loadCharacters(cursor)}
								>{cursor ? 'More characters' : 'Choose character'}</button
							>
						{/if}
						{#if !blocked && !busy}
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve(`/w/[world]/characters/new?scene=${encodeURIComponent(scene)}`, {
									world: encodeURIComponent(world)
								})}
								aria-label="Create a character"
								title="Create a character"
								><span class="m-icon" aria-hidden="true">person_add</span
								>{#if characters && !options.size}Create a character{/if}</a
							>
						{/if}
					{/if}
				{:else}
					{@render face()}<bdi class="m-composer__speakerName">{byline}</bdi>
				{/if}
			</div>
			{#if castPending && !blocked}
				<p class="m-field__help">Retry the cast change before posting.</p>
			{:else if needsSpeaker && !busy}
				<p class="m-field__help">
					{#if assigned.length && !first}Your assigned characters aren’t available. Ask for a cast
						change or post out of character.
					{:else if assigned.length}Choose an assigned character or post out of character.
					{:else if available}Resume your draft to keep its original speaker, or choose a speaker
						for a new post.{:else}Choose a speaker before posting.{/if}
				</p>
			{/if}
			{#if reply}
				<div class="replying">
					<span class="m-icon" aria-hidden="true">reply</span>
					<span
						>Replying to {parent
							? `place ${parent.seq + 1} · epoch ${parent.epoch}`
							: `post ${reply.uri.split('/').at(-1)}`}</span
					>
					<button
						type="button"
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						aria-label="Remove reply"
						disabled={busy}
						onclick={() => (reply = undefined)}
						><span class="m-icon" aria-hidden="true">close</span></button
					>
				</div>
			{/if}
			<div class="composer-body">
				<label class="m-visually-hidden" for="post-body">Write a post</label>
				<textarea
					id="post-body"
					autocomplete="off"
					class="m-composer__editor"
					bind:value={body}
					lang={prefs.writingLanguage || undefined}
					style:font-family={prefs.current.mono ? 'var(--font-mono)' : undefined}
					spellcheck={prefs.current.spellcheck}
					maxlength="65536"
					bind:this={editor}
					placeholder={prompt}
					rows="4"
					required
					aria-describedby="post-format-help"
					onkeydown={keydown}
					onfocus={() => {
						insertion = undefined;
						preview = false;
					}}
					disabled={busy}></textarea>
			</div>
			{#if tooLong}
				<p role="alert">This post is too long. Shorten it before posting.</p>
			{/if}
			{#if insertion}
				<ReferencePicker
					{world}
					initial={insertion.initial}
					onpick={insertReference}
					oncancel={cancelReference}
				/>
			{/if}
			{#if canChoose}
				<Attachments
					{author}
					{world}
					{scene}
					disabled={linkLocked || !!insertion}
					bind:images
					bind:busy={imageBusy}
				/>
				<div class="mentions">
					<MentionPicker
						{author}
						{filters}
						cast={mentionCast}
						name={mentionName}
						disabled={linkLocked || !!insertion}
						bind:mentions
					/>
				</div>
			{/if}
			{@render sceneActions()}
			{#if removed || choices.removed || changed}
				<p class="m-field__help" role="alert">
					{#if removed}Some images or mentions were removed. Check your choices.{/if}
					{#if choices.removed}An NPC or requested roll was cleared. Check your choices.{/if}
					{#if changed}The earlier post may already be public. Check the scene before starting
						another post.{/if}
					<button
						type="button"
						class="m-button m-button--variant_outline m-button--size_sm"
						disabled={blocked || busy}
						onclick={() => {
							if (changed) attempt = undefined;
							removed = false;
							choices.accept();
						}}>{changed ? 'Prepare a different post' : 'Use current selection'}</button
					>
				</p>
			{:else if uncertain && !busy}
				<p class="m-field__help" role="status">
					Check the scene first. Post retries the same version. Leaving this tab clears images,
					mentions, NPCs and requested rolls.
				</p>
			{/if}
			<div class="m-composer__foot composer-foot">
				<div class="m-composer__tools" role="group" aria-label="Formatting">
					{#each tools as tool (tool.mark)}
						<button
							type="button"
							class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
							title={tool.label}
							aria-label={tool.label}
							disabled={busy}
							onclick={() => format(tool.mark)}
							><span class="m-icon" aria-hidden="true">{tool.icon}</span></button
						>
					{/each}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm mention"
						title="{nameLink} (Ctrl+K or ⌘K)"
						aria-label={nameLink}
						aria-keyshortcuts="Control+k Meta+k"
						disabled={linkLocked || !!insertion}
						onclick={() => chooseReference('people')}
						><span class="m-icon" aria-hidden="true">alternate_email</span>{canChoose
							? 'Link a name'
							: 'Mention'}</button
					>
					<button
						type="button"
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						title="Insert a link to lore or a scene"
						aria-label="Insert link"
						disabled={linkLocked || !!insertion}
						onclick={() => chooseReference('lore')}
						><span class="m-icon" aria-hidden="true">link</span></button
					>
				</div>
				{#if choices.prompt}
					<span class="m-field__help"
						>Requested roll: <strong>{notation(choices.prompt.roll)}</strong></span
					>
				{:else}
					<RollPicker bind:roll disabled={blocked || busy} />
				{/if}
				{#if linkedProse}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						aria-expanded={preview}
						onclick={() => (preview = !preview)}>{preview ? 'Hide preview' : 'Preview post'}</button
					>
				{:else}
					<ProsePreview source={body} />
				{/if}
				{#if prefs.current.words}<WordCount
						body={postText(body, register)}
						language={prefs.writingLanguage}
					/>{/if}
				{#if !available || (saved && body)}
					{#if prefs.current.saveDrafts}
						<button
							type="button"
							class="m-button m-button--variant_outline m-button--size_sm"
							disabled={blocked ||
								busy ||
								pendingLink ||
								!unsaved ||
								(!!roll && !rollRequest(roll))}
							onclick={save}>Save draft</button
						>
					{/if}
				{:else}
					<button
						type="button"
						class="m-button m-button--variant_outline m-button--size_sm"
						disabled={blocked || busy || !!body || !!selection || imageBusy}
						onclick={resume}>Resume draft</button
					>
				{/if}
				{@render discardButton()}
				<div class="m-composer__submit">
					{#if ended}
						<button
							type="button"
							class="m-button m-button--variant_outline"
							disabled={blocked || busy || ended.op === replaced?.op || removed || changed}
							onclick={prepare}>Prepare new attempt</button
						>
					{:else}
						<button
							type="submit"
							class="m-button m-button--variant_filled"
							disabled={postBlocked || busy}
						>
							<span class="m-icon" aria-hidden="true">send</span>{action === 'post'
								? 'Posting…'
								: 'Post'}
						</button>
					{/if}
				</div>
			</div>
			{#key destination}
				<ReferenceDrawer
					actor={author}
					{world}
					audience="public"
					speaker={character?.split('/').at(-1)}
					disabled={linkLocked || !!insertion}
					onreturn={() => editor?.focus()}
					oninsert={({ row, target }) => {
						if (!target || linkLocked) return;
						chooseReference(target.kind === 'lore' ? 'lore' : 'people');
						insertReference(target, row.title);
					}}
					onquote={(text) => {
						if (linkLocked) return;
						editor?.focus();
						addQuote(text, true);
					}}
				/>
			{/key}
			{#if linkedProse && preview}
				<section
					class="m-prose preview"
					class:m-prose--ui={!inCharacter}
					aria-label="Post preview"
					dir="auto"
				>
					{#each postParts(body, register) as part, index (index)}{#if index % 2}{part}{:else}<Inline
								text={part}
								rich
							/>{/if}{/each}
				</section>
			{/if}
		</form>
		<p class="m-field__help" id="post-format-help">
			Posting publishes the text on your public account, even if this World refuses it.
			{#if canChoose}Images and mentions are public too. Saved drafts don’t include them.{/if}
			{#if npc || choices.prompt}Your NPC or requested roll will also be public, but isn’t saved in
				drafts.{/if}
			{#if prefs.current.saveDrafts}
				Saved drafts stay in this browser after sign-out. Avoid shared devices.
			{:else}
				Draft saving is off in <a href={resolve('/settings#writing')}>Writing settings</a>.
			{/if}
		</p>
		{@render draftStatus()}
	{/if}
	{#if showPanel && !folded}
		<PlayerNotes
			bind:this={notes}
			actor={author}
			{world}
			archived={notesArchived}
			concealed={suspended}
		/>
	{/if}
</dialog>
{#if closed || folded}{@render draftStatus()}{/if}
{#snippet draftStatus()}
	<p class="m-field__help" aria-live="polite">
		{#if notice}{notice}
		{:else if ended && ended.op === replaced?.op}The saved copy changed in another tab. Check that
			copy before posting.
		{:else if ended && unsentCharacter}The cast changed before your post was sent. Check the cast
			before trying again.
		{:else if ended}Posting closed before your post was sent. Prepare a new attempt when posting
			reopens.
		{:else if saved}{matches(saved.draft)
				? selection
					? 'Draft saved without images, mentions, NPCs or requested rolls.'
					: 'Draft saved in this browser.'
				: 'An earlier draft is saved. Changes are not saved automatically.'}
		{:else if available}{body
				? 'A draft is saved. Empty the editor to resume it.'
				: 'A draft is saved in this browser.'}
		{/if}
	</p>
{/snippet}

<style>
	dialog {
		position: static;
		margin: 0;
		width: 100%;
		max-width: none;
		border: 0;
		padding: 0;
		color: var(--ink);
		background: transparent;
	}
	dialog.folded {
		display: none;
	}
	dialog:modal {
		position: fixed;
		inset: 0;
		margin: auto;
		max-height: calc(100dvh - 24px);
		width: min(920px, 96vw);
		padding: 8px;
		background: var(--surface);
		border-radius: var(--radius-lg);
	}
	dialog::backdrop {
		background: var(--scrim);
	}
	.mentions {
		padding-inline: 14px;
	}
	dialog:modal .m-composer__editor {
		height: 55dvh;
	}
	dialog p {
		margin: 10px 12px;
	}
	.live-composer {
		grid-template-columns: minmax(0, 1fr);
		grid-template-rows: auto;
	}
	.dock-bar {
		position: sticky;
		bottom: max(12px, env(safe-area-inset-bottom));
		z-index: 6;
		padding: 6px;
		border: 1px solid var(--line);
		border-radius: var(--frame-radius, var(--radius-lg));
		background: var(--surface-raised);
		box-shadow: var(--elevation-3), var(--edge-light);
	}
	.dock-write,
	.replying {
		display: flex;
		align-items: center;
		gap: 12px;
		color: var(--ink-muted);
	}
	.dock-write {
		font: 400 15px/20px var(--font-ui);
		width: 100%;
		padding: 6px;
		min-height: 44px;
		background: transparent;
		border: 0;
		border-radius: var(--radius-md);
		cursor: pointer;
	}
	.dock-write:hover {
		background: var(--surface-quiet);
	}
	.dock-write .m-icon {
		margin-inline-start: auto;
	}
	.replying {
		font: var(--text-ui-meta);
		padding-inline: 16px;
		overflow-wrap: anywhere;
	}
	.m-composer__audience {
		order: 1;
	}
	.m-composer__editor {
		min-height: 104px;
	}
	.live-composer--ooc textarea {
		font-family: var(--font-ui);
	}
	@media (max-width: 600px) {
		.m-icon-button,
		.mention {
			min-width: 40px;
			min-height: 44px;
		}
	}
	.closed-draft {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font-family: var(--font-reading);
	}
	.live-composer--ooc {
		background-color: var(--surface-quiet);
	}
	.composer-head {
		gap: 6px;
		flex-wrap: wrap;
		padding-inline: 14px;
		padding-block: 10px;
	}
	.portrait {
		position: relative;
		overflow: hidden;
	}
	.picker {
		min-width: 0;
		max-width: 100%;
	}
	.picker select {
		min-width: 0;
		text-overflow: ellipsis;
		min-height: 44px;
		color: inherit;
		background: transparent;
		border: 0;
		cursor: pointer;
	}
	.picker option {
		background: var(--surface-raised);
	}
	.dock-write,
	.m-composer__speakerName {
		overflow-wrap: anywhere;
	}
	.register-select {
		width: auto;
		max-width: 100%;
		min-height: 34px;
		padding-block: 4px;
	}
	.composer-body {
		min-width: 0;
	}
	.preview {
		border-block-start: 1px solid var(--line);
		padding: 16px 20px;
		overflow-wrap: anywhere;
		white-space: pre-wrap;
	}
	.m-composer__tools,
	.composer-foot {
		flex-wrap: wrap;
	}
	.composer-foot {
		padding-inline: 14px;
		padding-block: 10px;
	}
</style>
