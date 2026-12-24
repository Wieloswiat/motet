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
	const provider = URL.parse(process.env.MOTET_APPVIEW_DEFAULT_PDS ?? '');

	const signupHost =
		provider?.protocol === 'https:' && !provider.port && provider.href === `${provider.origin}/`
			? provider.hostname
			: null;

	return {
		returnTo: url.searchParams.get('returnTo') ?? '/',
		signupHost,
		notice: loginNotice(url.searchParams.get('error'))
	};
};
