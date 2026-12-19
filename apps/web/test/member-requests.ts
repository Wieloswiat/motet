import { vi } from 'vitest';

export function replies(...responses: Response[]) {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(await request.json());

		return responses.shift() ?? Response.error();
	});

	return requests;
}
