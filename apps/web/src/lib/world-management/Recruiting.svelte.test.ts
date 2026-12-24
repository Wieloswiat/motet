import { expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import Application from './Application.svelte';
import Recruiting from './Recruiting.svelte';

// A long question moved before the character name must not jump back to Story for the player.
it('keeps the preview order across question types in the application', async () => {
	const fields = [
		{ id: 'pace', kind: 'short', label: 'Pace', required: true },
		{ id: 'origin', kind: 'long', label: 'Where did you grow up?', required: true },
		{ id: 'name', kind: 'short', label: 'Character name', required: true },
		{ id: 'pitch', kind: 'long', label: 'Background', required: true }
	];

	const details = {
		displayName: 'Shore',
		joinPolicy: 'approval',
		config: { recruiting: { fields } }
	};

	const preview = await render(Recruiting, { details });
	await preview.getByRole('button', { name: 'Preview the form' }).click();
	const form = preview.getByRole('group', { name: 'Form preview' });
	await expect
		.element(form)
		.toHaveTextContent(/Character.*Where did you grow up.*Character name.*Story.*Background/);
	await preview.unmount();

	const screen = await render(Application, {
		actor: 'did:plc:reader',
		archived: false,
		player: 'reader.example',
		send: () => {
			throw new Error('Review must precede submission');
		},
		result: {
			world: 'did:plc:shore',
			revision: 'form',
			member: false,
			closed: false,
			joinPolicy: 'approval',
			details,
			applications: []
		}
	});

	await screen.getByRole('checkbox').click();
	await screen.getByRole('textbox', { name: 'Pace' }).fill('Weekly');
	await screen.getByRole('button', { name: 'Character', exact: true }).click();
	const questions = screen.getByRole('textbox');
	await expect.element(questions.nth(0)).toHaveAccessibleName('Where did you grow up?');
	await expect.element(questions.nth(1)).toHaveAccessibleName('Character name');
	await expect.element(screen.getByRole('textbox', { name: 'Background' })).not.toBeInTheDocument();
});
