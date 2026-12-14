import type { Handle, ServerInit } from '@sveltejs/kit/hooks';
import { readFileSync } from 'node:fs';
import { building, dev } from '$app/env';
import { resolve as resolvePath } from '$app/paths';
import {
	type AdminConfig,
	ConfigError,
	getConfig,
	initConfig,
	loadConfig
} from '#lib/server/config.js';
import { crossSiteViolation } from '#lib/server/guard.js';
import { type IdentityRefusal, resolveIdentity } from '#lib/server/identity.js';
import { observeRequest, routeLabel, startMetricsServer } from '#lib/server/metrics.js';

const HEALTH_PATH = `${resolvePath('/')}healthz`;

const SIGN_IN_REQUIRED = { status: 401, body: 'sign in through the proxy' };
const FORBIDDEN = { status: 403, body: 'forbidden' };

const REFUSALS: Record<IdentityRefusal, { status: number; body: string }> = {
	missing_secret: SIGN_IN_REQUIRED,
	bad_secret: SIGN_IN_REQUIRED,
	missing_user: SIGN_IN_REQUIRED,
	user_not_allowed: FORBIDDEN
};

function refuse(reason: IdentityRefusal, path: string): Response {
	console.warn(JSON.stringify({ event: 'request_refused', reason, path }));
	const { status, body } = REFUSALS[reason];
	return new Response(body, {
		status,
		headers: { 'content-type': 'text/plain; charset=utf-8', 'cache-control': 'no-store' }
	});
}

// adapter-node awaits init before it listens, but a rejection there would surface as a stack
// trace; exiting here gives one line and guarantees the port is never opened.
function loadConfigOrExit(): AdminConfig {
	try {
		return loadConfig(process.env, (path) => readFileSync(path, 'utf8'));
	} catch (error) {
		if (dev || !(error instanceof ConfigError)) throw error;
		console.error(`snowblog-admin cannot start: ${error.message}`);
		process.exit(1);
	}
}

export const init: ServerInit = () => {
	if (building) return;
	const config = loadConfigOrExit();
	initConfig(config);
	if (config.metricsListen) startMetricsServer(config.metricsListen);
};

// The client build under the base path's _app/ is served by adapter-node before this hook runs,
// so it needs no identity; it holds the dashboard's own code and never anything a user wrote.
const authorize: Handle = async ({ event, resolve }) => {
	if (event.url.pathname === HEALTH_PATH) return Response.json({ status: 'ok' });

	const config = getConfig();
	const identity = resolveIdentity(event.request.headers, config);
	if (!identity.ok) return refuse(identity.reason, event.url.pathname);

	const violation = crossSiteViolation(event.request, config);
	if (violation !== null) return new Response(violation, { status: 403 });

	event.locals.user = identity.user;
	return resolve(event);
};

export const handle: Handle = async ({ event, resolve }) => {
	const started = performance.now();
	const response = await authorize({ event, resolve });
	observeRequest(
		event.request.method,
		routeLabel(event.route.id),
		response.status,
		(performance.now() - started) / 1000
	);
	return response;
};
