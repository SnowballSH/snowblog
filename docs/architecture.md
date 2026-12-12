# Architecture

## Working copy and published copy

Every post has a **working copy** — what the admin API reads and writes — and,
while its status is `published`, a **published copy** — the only thing public
reads serve. Saving edits the working copy; `publish` promotes the working
copy to the published copy; nothing else an author does changes a public
response.

| | Working copy | Published copy |
| --- | --- | --- |
| Post fields | `posts.default_language`, `posts.published_at` | `published_posts` |
| Tags | `post_tags` | `published_tags` |
| Translations (title, description, source) | `post_translations` | `published_translations` |
| Rendered HTML | `renders` | `published_renders` |
| Assets | `assets` | `published_assets` |

The `published_*` tables mirror the working tables column for column, so
promotion, discard and the migration are plain `INSERT … SELECT` statements
and both copies load through the same code into the same types
(`PostRecord` carries the working copy and an optional `PublishedCopy`).

- **Publish** (`set_status(Published)`) runs in one transaction: it applies
  the publish gate's precondition (the revision the gate checked), bumps the
  revision, and replaces the published copy with the working copy. The copy
  records that revision as `published_posts.revision`.
- **Unpublish / archive** remove the published copy and leave the working
  copy untouched. A published copy exists exactly when `status = 'published'`.
- **Discard** (`POST /admin/posts/{slug}/discard`) overwrites the working
  copy — fields, tags, translations, renders and assets — with the published
  copy. It is refused with `409 not_published` when there is nothing to
  restore.
- **Unpublished changes** are derived, not stored: the admin API compares the
  two copies (`default_language`, tags, `published_at`; each translation's
  title, description and source; the asset manifest) and reports
  `has_unpublished_changes` plus which parts differ. Editing something back
  to its published value therefore clears the flag.

What stays shared between the copies is the post's identity: `id`, `slug`,
`status` and `created_at`. A slug rename moves the public URL immediately,
exactly as before, because the slug is how both copies are addressed; the
asset URLs baked into published HTML then go stale and `rerender` repairs
them (see below).

### Assets

Assets are versioned by **copying**. `published_assets` holds a full copy of
every asset byte as of the last publish, keyed by `(post_id, path)`; public
asset URLs read only that table. Uploading, replacing or deleting an asset
changes `assets` alone, so a draft can swap an image under the same path
without the published page changing, and an asset deleted from the draft
keeps being served until the deletion is published. Preview and the
working-copy renders compile against `assets`; re-rendering the published
copy compiles against `published_assets`.

Copying was chosen over content-addressed blobs shared by both copies
because it needs no garbage collection and leaves the existing `assets`
table untouched, which keeps the migration additive. The cost is that a
published post stores its assets twice; assets are bounded by
`max_asset_bytes` and posts carry a handful of them.

### ETags

The post ETag is `"{published revision}-{language}-{input hash}-{renderer
version}"`, all four taken from the published copy. The working copy's
revision moves on every save and is deliberately not part of it, so saves
never invalidate public caches; a publish always does. Asset ETags are the
published asset's content hash.

### Read cost

Public reads load only what they return. The post list reads
`list_published_summaries`: the page of posts, then their tags and their
translations' titles and descriptions, in three queries inside one read
transaction, whatever the page size; sources and rendered HTML are loaded
only by post detail. An asset request carrying `If-None-Match` first reads
`get_published_asset_ref` (type and content hash, no content) and answers
304 from it; the blob is read only when a body is going to be sent, so an
unconditional request still costs one store operation and a failed
revalidation costs two.

### Rerender

`rerender` repairs both copies independently: the working copy from its own
source and assets, the published copy from its own. It is the one path
besides publish that rewrites published HTML, and it never changes what the
HTML is rendered *from* — it exists so a renderer upgrade or slug rename
reaches public pages without publishing whatever the working copy holds.
When both copies would compile identical input, the published copy reuses
the working copy's fresh render instead of compiling twice. A published
render is replaced only if the published copy is still the one the compile
started from (`published_posts.revision`).

### Migration `0002_published_copy`

Creates the five `published_*` tables and copies every `published` post's
current rows into them, with `published_posts.revision = posts.revision`.
The existing tables are neither altered nor rewritten, so each published
post keeps serving the same bytes under the same ETag, including the edge
cases the old schema allowed (a published translation with no render stays
listed and unrenderable; a published post with no `published_at` stays
undated). `crates/snowblog-core/tests/migration.rs` and
`crates/snowblog-server/tests/migration.rs` start from a database created by
`0001_schema.sql` alone and check the store contents and the public
responses.

A binary older than this migration refuses to open a migrated database
(sqlx rejects an applied migration it does not know). Rolling back the
service therefore means restoring the pre-upgrade database backup, or
dropping the `published_*` tables and the version-2 row of
`_sqlx_migrations`; the working tables are intact either way.

## Rendering pipeline

Typst compilation is embedded as a library (pinned `typst =0.15.1` with
`typst-html`, `typst-kit` for fonts, `typst-assets` for embedded fonts).
Rendering happens **on write**: every translation or asset mutation compiles
synchronously inside `spawn_blocking` under a wall-clock timeout, and the HTML
artifact is stored in the `renders` table with the renderer version and a
BLAKE3 `input_hash` over the source plus the sorted asset manifest. Public
reads never compile. A render is *stale* when its `input_hash` or
`renderer_version` no longer matches; staleness is derived, surfaced in the
admin API, and resolved by the `rerender` operation — never lazily on the
read path and never by auto-unpublishing.

A failed compile keeps the previous artifact: `renders` rows are replaced
only on success. Publishing requires a fresh, successful render for every
translation of the working copy; a blocked publish leaves the published copy
as it was.

The timeout aborts waiting on the compile, not the compile thread itself;
an abandoned thread finishes in the background and its result is discarded.

Compiles are bounded in number. A render takes one of
`max_concurrent_renders` slots (default 2) before the post's asset blobs are
read, and the slot travels into the compile thread, so it is released when
the compile ends rather than when its caller stops waiting. A timed-out or
aborted render therefore still counts against the bound until its thread
finishes, and renders that are waiting hold no blobs. A render that cannot
get a slot within the render timeout fails with a diagnostic, as any other
failed compile does. Asset blobs reach the compiler without being copied.

A post's working-copy assets may total at most `max_post_asset_bytes`
(default 32 MiB), checked inside the upload's transaction; an upload that
would exceed it answers 413 `post_assets_too_large`. The check is at upload
and not at render, so a post that is already over a lowered budget keeps
rendering and only refuses to grow.

Adversarial-review hardening (2026-08-07): `input_hash` covers the resolved
asset URL prefix in addition to source and asset manifest, so slug renames
mark renders stale and `rerender` repairs them; artifact writes are guarded
by the post revision captured when the compile started, so a slow render of
older input can never overwrite a newer artifact; the publish gate requires
the default language to have a fresh translation; post ETags include the
language and renderer version so re-renders after compiler upgrades and
same-source translations are cache-distinct; unmatched admin paths are
caught inside the auth layer (401 before existence disclosure); every error
response, including axum's built-in body-limit and body-parse rejections, is
normalized to problem+json; oversized sources are rejected before
persistence; the CLI honors the same render bounds and font directories as
the server.

## Spike findings (typst 0.15.1)

- Invocation: `typst::compile::<typst_html::HtmlDocument>(&world)` →
  `typst_html::html(&doc, &HtmlOptions { pretty: false })`. HTML export must
  be enabled by building the library with `Feature::Html`; every compile then
  emits a fixed "html export is under active development" warning, which the
  renderer filters out of stored diagnostics.
- The output is a complete HTML document (doctype, `<head>` with generated
  MathML CSS, `<body>`). v1 stores and serves it whole; consumers embed or
  extract as they see fit.
- Math renders as native MathML (`<math>` elements), no SVG fallback.
- `image()` natively emits `<img>` with a base64 data URI. Because data URIs
  inflate image-heavy posts (862 KB observed for one post), the renderer
  injects a `show image` rule that instead references
  `{asset_url_prefix}/{path}` when an asset URL prefix is configured
  (17 KB for the same post); without a prefix the data-URI behavior stands.
- Paged-only elements (`align`, `pad`, cetz canvases, `place`, …) are
  **dropped with a warning, including their content**. The renderer's
  injected preamble maps `align` to a `text-align` div and unwraps `pad`,
  both guarded on `target() == "html"` so `html.frame` subtrees still lay
  out correctly. cetz canvases are wrapped in `html.frame(...)` at import
  time (balanced-parenthesis wrap of `cetz.canvas(` call sites), which
  renders them as inline SVG.
- `#set page(...)` is ignored with a warning; the importer strips these
  lines from legacy sources to keep stored diagnostics clean.
- Typst packages resolve exclusively from the read-only vendored tree
  `vendor/packages/{namespace}/{name}/{version}` (currently `cetz 0.5.2`
  and its dependency `oxifmt 1.0.0`). No network access at render time.
- Path traversal outside the project root is structurally impossible in
  typst 0.15: `VirtualPath` normalization rejects escaping paths before the
  `World` is consulted; the `World` additionally serves project files only
  from the post's own in-memory asset set.
- Typst memoizes compilation in a process-global cache that only shrinks
  when asked. Every render ends with `comemo::evict`, which drops results
  unused for `MEMOIZED_RENDER_GENERATIONS` renders: consecutive previews of
  one draft still reuse each other's work, and resident memory stays
  bounded however many previews an editing session sends.

## Invariants

1. `default_language` always exists as a translation.
2. Publish requires fresh successful renders for all translations of the
   working copy; published posts may serve stale artifacts transiently after
   renderer upgrades.
3. One `revision` per post aggregate, bumped by every mutation (saves,
   publish, unpublish, archive, discard), checked via `If-Match` on all
   mutating admin endpoints (412 mismatch / 428 missing).
4. Failed renders never overwrite artifacts.
5. Hard delete only; no history tables. The published copy is the single
   retained version, not a history: publishing replaces it and unpublishing
   deletes it.
6. Public reads are served from the published copy only. No save — of a
   translation, post metadata or an asset — changes a public response body,
   status or ETag; only publish, unpublish, archive and delete do, plus
   `rerender` recompiling unchanged published input and a slug rename moving
   the URL.
7. A published copy exists if and only if `status = 'published'`, and it is
   written only inside the transaction that sets that status (or by
   `rerender` replacing a render of an unchanged copy).
8. Every mutator runs in a transaction opened with `BEGIN IMMEDIATE`. Each
   one reads the post's revision before it writes, and a deferred
   transaction that upgrades after another connection has committed fails at
   once with `SQLITE_BUSY_SNAPSHOT`, which `busy_timeout` cannot wait out.
   Taking the write lock first makes overlapping writers queue.
9. Internal failures (`StoreError::Db`, `StoreError::Constraint`) are logged
   and answered with a fixed detail; database error text never reaches a
   response body.

## Migration record (2026-08-07)

`snowblog import` against the SnowballSH portfolio blog directory (11 `.typ`
files) imported 8 posts — all published, none blocked: `abc_457`, `arc_224`,
`birthday_2026` (en+zh), `college_year_1` (3 assets),
`fifth_grader_set_theory` (en+zh), `first_blog` (en+zh), `fun_integral_1`,
`imo_2026` (cetz → inline SVG). `.zh.typ` files import as `zh` translations
of their base post; their standalone `hidden: true` flags (an Astro-era
artifact) are ignored, and commented-out flags are ignored by the AST-based
frontmatter parser. Adaptations applied: `#set page` stripped, cetz canvases
wrapped in `html.frame`. Verified over HTTP: health, list order, per-language
detail, asset serving, admin 404 without a token file.

## API

Versioned REST JSON under `/api/v1`; errors are RFC 9457
`application/problem+json` with a stable `code`. Public surface: `health`,
list published posts, post detail per language (with ETag/304), post assets —
all read from the published copy.
Admin surface under `/api/v1/admin`, gated by a bearer token loaded from a
file; without a configured token file the admin router is not mounted.
Each admin post carries its working copy, a `published` summary (or `null`),
`has_unpublished_changes` and `unpublished_changes`; `preview` compiles a
supplied source against the working copy's assets without persisting.
See the server crate's route modules for the full contract.
