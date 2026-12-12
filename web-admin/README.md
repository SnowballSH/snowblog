# web-admin

A SvelteKit backend-for-frontend (BFF) that gives operators a browser UI for
managing snowblog content: creating, editing, previewing, publishing, and
unpublishing Typst posts against the existing snowblog admin API. Browser
JavaScript never talks to the admin API directly — every request to
snowblog, including the bearer token that authorizes it, is made from server
routes running in this app.

The app trusts a reverse proxy in front of it to authenticate the operator
and forward their identity in a header; it never renders anything, and never
proxies any admin API call, without a recognized identity.

## Configuration

The app fails closed: it refuses to start unless every required variable is
present and valid.

| Variable                        | Meaning                                                                                      | Behavior when missing     |
| ------------------------------- | -------------------------------------------------------------------------------------------- | ------------------------- |
| `SNOWBLOG_API_URL`              | Origin of the snowblog admin API this app calls                                              | refuse to start           |
| `SNOWBLOG_ADMIN_TOKEN_FILE`     | Path to a file holding the bearer token used to authenticate to the admin API                | refuse to start           |
| `ADMIN_IDENTITY_HEADER`         | Name of the request header carrying the authenticated operator's username                    | defaults to `Remote-User` |
| `ADMIN_ALLOWED_USERS`           | Comma-separated allowlist of usernames permitted to use the dashboard                        | refuse to start           |
| `ORIGIN`                        | Public origin of this app, used for SvelteKit's built-in origin checking on form submissions | refuse to start           |
| `SNOWBLOG_ADMIN_METRICS_LISTEN` | Address the Prometheus exposition endpoint listens on                                        | metrics stay disabled     |
| `BODY_SIZE_LIMIT`               | Largest request body the server accepts; must exceed the snowblog API's asset limit          | defaults to `512K`        |

There is no partial startup: without a usable identity header configuration
and a readable, non-empty token file, the app does not serve requests.

`BODY_SIZE_LIMIT` is read by the adapter-node server and bounds every form
submission: multipart asset uploads, and translation sources, which travel
URL-encoded and grow in transit. A request over the limit is answered 413
before it reaches the API, so keep the limit above the API's asset limit
(`SNOWBLOG_MAX_ASSET_BYTES`, 5 MiB by default). `Containerfile.admin` sets it
to `8M`; raise both together.

## Development

```sh
bun install
SNOWBLOG_API_URL=http://127.0.0.1:8080 \
SNOWBLOG_ADMIN_TOKEN_FILE=/path/to/token \
ADMIN_ALLOWED_USERS=dev \
ORIGIN=http://localhost:5173 \
bun run dev
```

In development, the identity header this app trusts (`Remote-User` unless
`ADMIN_IDENTITY_HEADER` is set) is not injected by anything running
locally — inject it yourself with any header-modifying HTTP client (a
browser extension, a local reverse proxy, or `curl -H`) so the app can
authorize requests as `dev`.

Other useful scripts: `bun run build`, `bun run check`, `bun run lint`,
`bun run format`, `bun run test`.

## Base path

The app is mounted under `/blogs` (`paths.base` in the `sveltekit()` options
in `vite.config.ts`), so every route, redirect, form action, and built asset
URL lives under `/blogs/...` and the health check is served at
`/blogs/healthz`. `paths.relative` is `false`, so `resolve()` from
`$app/paths` always returns the full `/blogs/...` path, on the server as in
the browser, rather than one relative to the request being handled. A request
outside that prefix is not routed at all. The root path is deliberately left
free for a future top-level admin dashboard to live at the domain root.

## Genericity

This app's code never names a specific deployment: no reverse proxy,
identity provider, hosting platform, or hostname. Every fact about where and
how it runs — the API it talks to, who may use it, where it is reachable —
arrives as configuration. It is deployable standalone, wherever a caller can
supply the variables above and put a proxy in front of it that sets the
identity header after authenticating the operator.
