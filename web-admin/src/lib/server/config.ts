import { digestSecret, PROXY_SECRET_HEADER } from './identity.js';

export interface AdminConfig {
	apiUrl: string;
	adminToken: string;
	identityHeader: string;
	allowedUsers: ReadonlySet<string>;
	proxySecretDigest: Uint8Array;
	origin: string;
	metricsListen: string | null;
}

export class ConfigError extends Error {
	override readonly name = 'ConfigError';
}

type Env = Record<string, string | undefined>;
type ReadFile = (path: string) => string;

const MIN_PROXY_SECRET_LENGTH = 32;
const DEFAULT_IDENTITY_HEADER = 'Remote-User';
const ERRNO_CODE = /^E[A-Z0-9]+$/;

function required(env: Env, key: string): string {
	const value = env[key]?.trim();
	if (!value) throw new ConfigError(`${key} is required`);
	return value;
}

// Only the system's code for the failure (ENOENT, EACCES) is repeated: an error's message could
// carry anything, and nothing read from a secret file may reach a log.
function errnoCodeOf(error: unknown): string | null {
	const code = error instanceof Error && 'code' in error ? error.code : null;
	return typeof code === 'string' && ERRNO_CODE.test(code) ? code : null;
}

function readSecretFile(env: Env, variable: string, readFile: ReadFile): string {
	const path = required(env, variable);
	try {
		return readFile(path).trim();
	} catch (error) {
		const code = errnoCodeOf(error);
		const reason = `${variable}: the file it names cannot be read`;
		throw new ConfigError(code === null ? reason : `${reason} (${code})`);
	}
}

function readAdminToken(env: Env, readFile: ReadFile): string {
	const token = readSecretFile(env, 'SNOWBLOG_ADMIN_TOKEN_FILE', readFile);
	if (!token) throw new ConfigError('SNOWBLOG_ADMIN_TOKEN_FILE: the file it names holds no token');
	return token;
}

function readProxySecretDigest(env: Env, readFile: ReadFile): Uint8Array {
	const secret = readSecretFile(env, 'ADMIN_PROXY_SECRET_FILE', readFile);
	if (secret.length < MIN_PROXY_SECRET_LENGTH) {
		throw new ConfigError(
			`ADMIN_PROXY_SECRET_FILE: must hold a secret of at least ${MIN_PROXY_SECRET_LENGTH} characters`
		);
	}
	return digestSecret(secret);
}

function identityHeaderFrom(env: Env): string {
	const header = (env.ADMIN_IDENTITY_HEADER?.trim() || DEFAULT_IDENTITY_HEADER).toLowerCase();
	if (header === PROXY_SECRET_HEADER) {
		throw new ConfigError('ADMIN_IDENTITY_HEADER: must not name the proxy-secret header');
	}
	return header;
}

function allowedUsersFrom(env: Env): ReadonlySet<string> {
	const users = new Set(
		required(env, 'ADMIN_ALLOWED_USERS')
			.split(',')
			.map((user) => user.trim())
			.filter(Boolean)
	);
	if (users.size === 0) throw new ConfigError('ADMIN_ALLOWED_USERS names no users');
	return users;
}

export function loadConfig(env: Env, readFile: ReadFile): AdminConfig {
	const adminToken = readAdminToken(env, readFile);
	const proxySecretDigest = readProxySecretDigest(env, readFile);
	return {
		apiUrl: required(env, 'SNOWBLOG_API_URL').replace(/\/$/, ''),
		adminToken,
		identityHeader: identityHeaderFrom(env),
		allowedUsers: allowedUsersFrom(env),
		proxySecretDigest,
		origin: required(env, 'ORIGIN'),
		metricsListen: env.SNOWBLOG_ADMIN_METRICS_LISTEN?.trim() || null
	};
}

let active: AdminConfig | null = null;

export function initConfig(config: AdminConfig): void {
	active = config;
}

export function getConfig(): AdminConfig {
	if (!active) throw new Error('configuration is not initialized');
	return active;
}
