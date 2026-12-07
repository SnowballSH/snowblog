import { PAGE_SIZE, type PostDetail, type PostListPage, type PostSummary } from './types.js';

export const READ_TIMEOUT_MS = 10_000;

export class ApiError extends Error {
	constructor(
		public readonly status: number,
		message: string
	) {
		super(message);
		this.name = 'ApiError';
	}
}

export function apiBase(): string {
	const base = process.env.SNOWBLOG_API_URL;
	if (!base) {
		throw new Error('SNOWBLOG_API_URL is not configured');
	}
	return base.replace(/\/+$/, '');
}

function isTimeout(cause: unknown): boolean {
	return cause instanceof Error && cause.name === 'TimeoutError';
}

function transportError(path: string, cause: unknown): ApiError {
	return isTimeout(cause)
		? new ApiError(504, `snowblog API timed out after ${READ_TIMEOUT_MS} ms for ${path}`)
		: new ApiError(502, `snowblog API unreachable: ${String(cause)}`);
}

async function requestJson<T>(fetchFn: typeof fetch, path: string): Promise<T> {
	let response: Response;
	try {
		response = await fetchFn(`${apiBase()}${path}`, {
			signal: AbortSignal.timeout(READ_TIMEOUT_MS)
		});
	} catch (cause) {
		throw transportError(path, cause);
	}
	if (!response.ok) {
		throw new ApiError(response.status, `snowblog API responded ${response.status} for ${path}`);
	}
	try {
		return (await response.json()) as T;
	} catch (cause) {
		throw transportError(path, cause);
	}
}

export async function fetchPostList(fetchFn: typeof fetch, page: number): Promise<PostListPage> {
	if (!Number.isInteger(page) || page < 1) {
		throw new ApiError(404, `no such page: ${page}`);
	}
	const offset = (page - 1) * PAGE_SIZE;
	const body = await requestJson<{ posts: PostSummary[] }>(
		fetchFn,
		`/api/v1/posts?limit=${PAGE_SIZE + 1}&offset=${offset}`
	);
	return {
		posts: body.posts.slice(0, PAGE_SIZE),
		page,
		hasNext: body.posts.length > PAGE_SIZE
	};
}

export async function fetchPost(
	fetchFn: typeof fetch,
	slug: string,
	language?: string
): Promise<PostDetail> {
	const query = language ? `?language=${encodeURIComponent(language)}` : '';
	return requestJson<PostDetail>(fetchFn, `/api/v1/posts/${encodeURIComponent(slug)}${query}`);
}
