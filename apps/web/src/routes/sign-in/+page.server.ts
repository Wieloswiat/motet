import { signupHost } from '#lib/server/appview.js';
import type { PageServerLoad } from './$types';

function loginNotice(error: string | null): string {
	switch (error) {
		case 'cancelled':
			return 'You cancelled sign-in at your account provider. You can try again.';
		case 'duplicate':
			return 'That account is already signed in. Choose it from the account menu.';
		case 'changed':
			return 'Your accounts changed during sign-in. Check the account menu before trying again.';
		case 'failed':
			return 'Sign-in didn’t finish. Check your account and try again.';
		default:
			return '';
	}
}

export const load: PageServerLoad = ({ url }) => {
	return {
		returnTo: url.searchParams.get('returnTo') ?? '/',
		signupHost: signupHost(),
		notice: loginNotice(url.searchParams.get('error'))
	};
};
