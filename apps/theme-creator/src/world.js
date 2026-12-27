const channel = 'motet-theme-v2';

// Decode a structured-clone message, not a string from the URL.
function validId(id) {
	// oxlint-disable-next-line anti-slop/no-runtime-typeof
	return typeof id === 'string' && id.length > 0 && id.length <= 128;
}

/** A World editor belongs to one opening of its parent dialog. Never rebind an open draft. */
export function connectWorld(frame, open, failed) {
	const {
		parent,
		location: { origin }
	} = frame;

	if (parent === frame || origin === 'null') {
		failed();

		return;
	}

	function initialize(event) {
		if (event.origin !== origin || event.source !== parent) return;
		const data = event.data;

		if (data?.channel !== channel || data.type !== 'init' || !validId(data.id)) return;

		frame.removeEventListener('message', initialize);

		const id = data.id;

		const send = (type, fields) => parent.postMessage({ channel, type, id, ...fields }, origin);

		let previous;

		const session = {
			// The parent removes a private frame on tab loss, before postMessage can reply.
			onPause(snapshot) {
				if (data.canPause !== true) return;
				frame.addEventListener('motet:pause-theme', ({ detail }) => {
					if (detail?.id === id) detail.draft = snapshot();
				});
			},
			dirty(dirty) {
				if (previous === dirty) return;
				previous = dirty;
				send('dirty', { dirty });
			},
			apply(record, basedOn) {
				send('apply', { record, basedOn });
			},
			cancel() {
				send('cancel');
			}
		};

		try {
			open(data, session);

			if (previous === undefined) session.dirty(false);
		} catch {
			send('error');
			failed();
		}
	}

	frame.addEventListener('message', initialize);
	parent.postMessage({ channel, type: 'ready' }, origin);
}
