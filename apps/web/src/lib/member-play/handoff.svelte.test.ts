import { afterEach, expect, it, vi } from 'vitest';
import { consumeWorld, prepareWorld } from './handoff.js';

const actor = 'did:plc:reader';
const world = 'did:plc:midnight';

afterEach(() => {
	vi.useRealTimers();
});

// A preloaded picker must neither learn the destination nor steal it from the real navigation.
it('offers one choice at mount, with no restorable copy for Back or Reload', () => {
	const choice = prepareWorld(actor, world);
	expect(consumeWorld(actor)).toBeUndefined();
	choice?.arrive();
	const publicState = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);
	expect(publicState).not.toContain(world);
	expect(publicState).not.toContain(encodeURIComponent(world));
	expect(consumeWorld(actor)?.world).toBe(world);
	expect(consumeWorld(actor)).toBeUndefined();
});

it('passes the chosen page to one mount, not a restored navigation or another account', () => {
	const scene = { choice: 'a'.repeat(64), cursor: 'sealed-page' };
	prepareWorld(actor, world, scene)?.arrive();
	const state = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);
	expect(state).not.toContain(scene.choice);
	expect(state).not.toContain(scene.cursor);
	expect(consumeWorld(actor)).toEqual({ world, scene });
	expect(consumeWorld(actor)).toBeUndefined();
	prepareWorld(actor, world, scene)?.arrive();
	expect(consumeWorld('did:plc:other')).toBeUndefined();
	expect(consumeWorld(actor)).toBeUndefined();
});

// Refusing only the current read could revive the old choice after a second switch.
it('discards the destination when a different player reaches the picker', () => {
	prepareWorld(actor, world)?.arrive();
	expect(consumeWorld('did:plc:other')).toBeUndefined();
	expect(consumeWorld(actor)).toBeUndefined();
});

// A slower failed navigation must not clear a later choice or restore the old one.
it('lets a second click replace an abandoned navigation', () => {
	const original = prepareWorld(actor, world);
	original?.cancel();
	prepareWorld(actor, 'did:plc:dawn')?.arrive();
	original?.arrive();
	original?.cancel();
	expect(consumeWorld(actor)?.world).toBe('did:plc:dawn');
});

// The clock can advance while timers in a suspended page are stopped.
it('rejects a stale click even before its cleanup timer runs', () => {
	vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] });
	const choice = prepareWorld(actor, world);
	vi.setSystemTime(Date.now() + 60_000);
	choice?.arrive();
	expect(consumeWorld(actor)).toBeUndefined();
});

it.each([
	'motet:changing-account',
	'motet:leaving-account',
	'motet:stale-account',
	'motet:account-check-failed',
	'pagehide'
])('cannot resume an in-flight or just committed selection after %s', (event) => {
	const loading = prepareWorld(actor, world);
	window.dispatchEvent(new Event(event));
	loading?.arrive();
	expect(consumeWorld(actor)).toBeUndefined();
	prepareWorld(actor, world)?.arrive();
	window.dispatchEvent(new Event(event));
	expect(consumeWorld(actor)).toBeUndefined();
});
