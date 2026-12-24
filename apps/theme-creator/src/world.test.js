import assert from 'node:assert/strict';
import { test } from 'node:test';
import { connectWorld } from './world.js';

const origin = 'https://motet.test';
const channel = 'motet-theme-v2';

function dialog() {
	const messages = [];

	const parent = {
		postMessage(data, target) {
			assert.equal(target, origin);
			messages.push(structuredClone(data));
		}
	};

	const frame = Object.assign(new EventTarget(), { parent, location: { origin } });

	function initialize(id, overrides) {
		const data = { channel, type: 'init', id, title: 'Private title' };
		frame.dispatchEvent(
			Object.assign(new Event('message'), { source: parent, origin, data }, overrides)
		);
	}

	return { frame, initialize, messages };
}

test('a sibling, foreign document or late init cannot take over an open theme', () => {
	const { frame, initialize, messages } = dialog();
	const opened = [];
	connectWorld(frame, (data) => opened.push(data.id), assert.fail);
	initialize('sibling', { source: {} });
	initialize('foreign', { origin: 'https://elsewhere.test' });
	initialize('');
	initialize('current');
	initialize('late');

	assert.deepEqual(opened, ['current']);
	assert.deepEqual(messages, [
		{ channel, type: 'ready' },
		{ channel, type: 'dirty', id: 'current', dirty: false }
	]);
});

test('dirty and cancel disclose no title or record, even when cancellation is declined', () => {
	const { frame, initialize, messages } = dialog();
	let editor;
	connectWorld(
		frame,
		(_, session) => {
			editor = session;
		},
		assert.fail
	);
	const id = 'editing';
	initialize(id);
	editor.dirty(true);
	editor.dirty(true);
	editor.cancel();
	editor.dirty(false);
	const record = { palette: { primary: '#123456' }, material: { grain: 3 } };
	editor.dirty(true);
	editor.apply(record, 'neon');

	assert.deepEqual(messages.slice(2), [
		{ channel, type: 'dirty', id, dirty: true },
		{ channel, type: 'cancel', id },
		{ channel, type: 'dirty', id, dirty: false },
		{ channel, type: 'dirty', id, dirty: true },
		{ channel, type: 'apply', id, record, basedOn: 'neon' }
	]);
});

test('a failed initialization cannot acknowledge or leak a rejected record', () => {
	const { frame, initialize, messages } = dialog();
	let failed = false;
	connectWorld(
		frame,
		(data) => {
			throw new Error(data.title);
		},
		() => {
			failed = true;
		}
	);
	initialize('invalid');
	initialize('another');

	assert.ok(failed);
	assert.deepEqual(messages, [
		{ channel, type: 'ready' },
		{ channel, type: 'error', id: 'invalid' }
	]);
});
