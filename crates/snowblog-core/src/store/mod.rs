mod assets;
mod error;
mod posts;
mod published;
mod renders;
mod translations;
mod types;

pub use error::StoreError;
pub use types::{
    Asset, AssetInput, AssetRef, DraftChanges, NewPost, Post, PostFilter, PostPatch, PostRecord,
    PublishedCopy, PublishedFilter, PublishedPost, PublishedSummary, RenderArtifact, StoredRender,
    Translation, TranslationInput, TranslationSummary,
};

use std::path::Path;
use std::str::FromStr;
use std::time::Instant;

use jiff::Timestamp;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::domain::{Diagnostic, Language, PostId, PostStatus, Revision, Slug};
use crate::telemetry::{StoreOperation, record_store};

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContentCounts {
    pub draft: u64,
    pub published: u64,
    pub archived: u64,
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);
        Self::connect(options, SqlitePoolOptions::new()).await
    }

    pub async fn in_memory() -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("static options")
            .foreign_keys(true);
        let pool_options = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None);
        Self::connect(options, pool_options).await
    }

    async fn connect(
        options: SqliteConnectOptions,
        pool_options: SqlitePoolOptions,
    ) -> Result<Self, StoreError> {
        let pool = pool_options.connect_with(options).await?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| StoreError::Constraint(e.to_string()))?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Every mutator reads before it writes. A deferred transaction that
    /// upgrades after another connection has committed fails at once with
    /// SQLITE_BUSY_SNAPSHOT, which `busy_timeout` cannot wait out; taking the
    /// write lock up front makes overlapping writers queue instead.
    pub(crate) async fn begin_write(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, StoreError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    pub async fn content_counts(&self) -> Result<ContentCounts, StoreError> {
        let row = sqlx::query(
            "SELECT
                 COALESCE(SUM(CASE WHEN status = 'draft' THEN 1 ELSE 0 END), 0) AS draft,
                 COALESCE(SUM(CASE WHEN status = 'published' THEN 1 ELSE 0 END), 0) AS published,
                 COALESCE(SUM(CASE WHEN status = 'archived' THEN 1 ELSE 0 END), 0) AS archived
             FROM posts",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(ContentCounts {
            draft: row.get::<i64, _>("draft") as u64,
            published: row.get::<i64, _>("published") as u64,
            archived: row.get::<i64, _>("archived") as u64,
        })
    }

    pub async fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = TRUE",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn get_post(&self, slug: &Slug) -> Result<Option<PostRecord>, StoreError> {
        let started = Instant::now();
        let result = async {
            let row = sqlx::query("SELECT * FROM posts WHERE slug = ?")
                .bind(slug.as_str())
                .fetch_optional(&self.pool)
                .await?;
            match row {
                Some(row) => Ok(Some(self.load_record(&row).await?)),
                None => Ok(None),
            }
        }
        .await;
        record_store(StoreOperation::GetPost, &result, started.elapsed());
        result
    }

    pub async fn list_posts(&self, filter: PostFilter) -> Result<Vec<PostRecord>, StoreError> {
        let started = Instant::now();
        let result = async {
            let rows = sqlx::query(
                "SELECT DISTINCT p.* FROM posts p
                 LEFT JOIN post_tags t ON t.post_id = p.id
                 WHERE (?1 IS NULL OR p.status = ?1)
                   AND (?2 IS NULL OR t.tag = ?2)
                 ORDER BY p.published_at IS NULL, p.published_at DESC, p.created_at DESC
                 LIMIT ?3 OFFSET ?4",
            )
            .bind(filter.status.map(PostStatus::as_str))
            .bind(filter.tag.as_deref())
            .bind(filter.limit)
            .bind(filter.offset)
            .fetch_all(&self.pool)
            .await?;
            let mut records = Vec::with_capacity(rows.len());
            for row in &rows {
                records.push(self.load_record(row).await?);
            }
            Ok(records)
        }
        .await;
        record_store(StoreOperation::ListPosts, &result, started.elapsed());
        result
    }

    async fn load_record(&self, row: &sqlx::sqlite::SqliteRow) -> Result<PostRecord, StoreError> {
        let id: String = row.get("id");
        let content = self.load_content(&id, &DRAFT_COPY).await?;
        let published = self.load_published_copy(&id).await?;
        Ok(PostRecord {
            post: row_to_post(row, content.tags)?,
            translations: content.translations,
            renders: content.renders,
            asset_manifest: content.asset_manifest,
            published,
        })
    }

    async fn load_content(
        &self,
        id: &str,
        queries: &CopyQueries,
    ) -> Result<CopyContent, StoreError> {
        let tags = sqlx::query_scalar::<_, String>(queries.tags)
            .bind(id)
            .fetch_all(&self.pool)
            .await?;

        let translations = sqlx::query(queries.translations)
            .bind(id)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| {
                Ok(Translation {
                    language: parse_language(r.get("language"))?,
                    title: r.get("title"),
                    description: r.get("description"),
                    source: r.get("source"),
                    updated_at: parse_timestamp(r.get("updated_at"))?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;

        let renders = sqlx::query(queries.renders)
            .bind(id)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| {
                let warnings: Vec<Diagnostic> =
                    serde_json::from_str(r.get::<String, _>("warnings").as_str())
                        .map_err(|e| StoreError::Constraint(e.to_string()))?;
                Ok(StoredRender {
                    language: parse_language(r.get("language"))?,
                    html: r.get("html"),
                    renderer_version: r.get("renderer_version"),
                    input_hash: r.get("input_hash"),
                    warnings,
                    rendered_at: parse_timestamp(r.get("rendered_at"))?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;

        let asset_manifest = sqlx::query(queries.assets)
            .bind(id)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| AssetRef {
                path: r.get("path"),
                content_type: r.get("content_type"),
                content_hash: r.get("content_hash"),
            })
            .collect();

        Ok(CopyContent {
            tags,
            translations,
            renders,
            asset_manifest,
        })
    }

    async fn load_published_copy(&self, id: &str) -> Result<Option<PublishedCopy>, StoreError> {
        let row = sqlx::query(
            "SELECT revision, default_language, published_at, promoted_at
             FROM published_posts WHERE post_id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let content = self.load_content(id, &PUBLISHED_COPY).await?;
        let published_at: Option<String> = row.get("published_at");
        Ok(Some(PublishedCopy {
            revision: Revision(row.get::<i64, _>("revision")),
            promoted_at: parse_timestamp(row.get("promoted_at"))?,
            default_language: parse_language(row.get("default_language"))?,
            tags: content.tags,
            published_at: published_at.map(parse_timestamp).transpose()?,
            translations: content.translations,
            renders: content.renders,
            asset_manifest: content.asset_manifest,
        }))
    }

    pub(crate) async fn fetch_record_by_id(&self, id: &str) -> Result<PostRecord, StoreError> {
        let row = sqlx::query("SELECT * FROM posts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NotFound)?;
        self.load_record(&row).await
    }
}

struct CopyContent {
    tags: Vec<String>,
    translations: Vec<Translation>,
    renders: Vec<StoredRender>,
    asset_manifest: Vec<AssetRef>,
}

/// The working copy and the published copy share one shape; these are the
/// per-copy queries that read it, each bound to a post id.
struct CopyQueries {
    tags: &'static str,
    translations: &'static str,
    renders: &'static str,
    assets: &'static str,
}

const DRAFT_COPY: CopyQueries = CopyQueries {
    tags: "SELECT tag FROM post_tags WHERE post_id = ? ORDER BY tag",
    translations: "SELECT language, title, description, source, updated_at
                   FROM post_translations WHERE post_id = ? ORDER BY language",
    renders: "SELECT language, html, renderer_version, input_hash, warnings, rendered_at
              FROM renders WHERE post_id = ? ORDER BY language",
    assets: "SELECT path, content_type, content_hash FROM assets WHERE post_id = ? ORDER BY path",
};

const PUBLISHED_COPY: CopyQueries = CopyQueries {
    tags: "SELECT tag FROM published_tags WHERE post_id = ? ORDER BY tag",
    translations: "SELECT language, title, description, source, updated_at
                   FROM published_translations WHERE post_id = ? ORDER BY language",
    renders: "SELECT language, html, renderer_version, input_hash, warnings, rendered_at
              FROM published_renders WHERE post_id = ? ORDER BY language",
    assets: "SELECT path, content_type, content_hash
             FROM published_assets WHERE post_id = ? ORDER BY path",
};

pub(crate) struct LockedPost {
    pub id: String,
    pub revision: Revision,
    pub default_language: Language,
}

pub(crate) async fn lock_post(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slug: &Slug,
    expected: Revision,
) -> Result<LockedPost, StoreError> {
    let row = sqlx::query("SELECT id, revision, default_language FROM posts WHERE slug = ?")
        .bind(slug.as_str())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    let locked = LockedPost {
        id: row.get("id"),
        revision: Revision(row.get::<i64, _>("revision")),
        default_language: parse_language(row.get("default_language"))?,
    };
    if locked.revision != expected {
        return Err(StoreError::RevisionMismatch {
            expected,
            actual: locked.revision,
        });
    }
    Ok(locked)
}

pub(crate) async fn bump_revision(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    post_id: &str,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE posts SET revision = revision + 1, updated_at = ? WHERE id = ?")
        .bind(now_string())
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) fn now_string() -> String {
    Timestamp::now().to_string()
}

pub(crate) fn parse_timestamp(value: String) -> Result<Timestamp, StoreError> {
    value
        .parse()
        .map_err(|_| StoreError::Constraint(format!("invalid timestamp {value:?}")))
}

pub(crate) fn parse_language(value: String) -> Result<Language, StoreError> {
    Language::parse(&value).map_err(|e| StoreError::Constraint(e.to_string()))
}

pub(crate) fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.is_unique_violation())
}

fn row_to_post(row: &sqlx::sqlite::SqliteRow, tags: Vec<String>) -> Result<Post, StoreError> {
    let published_at: Option<String> = row.get("published_at");
    Ok(Post {
        id: PostId::parse(row.get::<String, _>("id").as_str())
            .map_err(|e| StoreError::Constraint(e.to_string()))?,
        slug: Slug::parse(row.get::<String, _>("slug").as_str())
            .map_err(|e| StoreError::Constraint(e.to_string()))?,
        status: row
            .get::<String, _>("status")
            .parse::<PostStatus>()
            .map_err(|e| StoreError::Constraint(e.to_string()))?,
        default_language: parse_language(row.get("default_language"))?,
        revision: Revision(row.get::<i64, _>("revision")),
        tags,
        published_at: published_at.map(parse_timestamp).transpose()?,
        created_at: parse_timestamp(row.get("created_at"))?,
        updated_at: parse_timestamp(row.get("updated_at"))?,
    })
}
