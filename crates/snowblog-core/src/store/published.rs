use std::collections::HashMap;
use std::time::Instant;

use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use super::{
    Asset, AssetRef, PostRecord, PublishedFilter, PublishedPost, PublishedSummary, RenderArtifact,
    Store, StoreError, TranslationSummary, bump_revision, lock_post, parse_language,
    parse_timestamp,
};
use crate::domain::{Language, PostId, Revision, Slug};
use crate::telemetry::{StoreOperation, record_store};

type Tx<'a> = sqlx::Transaction<'a, sqlx::Sqlite>;

const COPY_DRAFT_TO_PUBLISHED: [&str; 5] = [
    "INSERT INTO published_posts (post_id, revision, default_language, published_at, promoted_at)
     SELECT id, revision, default_language, published_at, updated_at FROM posts WHERE id = ?",
    "INSERT INTO published_tags (post_id, tag)
     SELECT post_id, tag FROM post_tags WHERE post_id = ?",
    "INSERT INTO published_translations
         (post_id, language, title, description, source, updated_at)
     SELECT post_id, language, title, description, source, updated_at
     FROM post_translations WHERE post_id = ?",
    "INSERT INTO published_renders
         (post_id, language, html, renderer_version, input_hash, warnings, rendered_at)
     SELECT post_id, language, html, renderer_version, input_hash, warnings, rendered_at
     FROM renders WHERE post_id = ?",
    "INSERT INTO published_assets
         (post_id, path, content, content_type, content_hash, updated_at)
     SELECT post_id, path, content, content_type, content_hash, updated_at
     FROM assets WHERE post_id = ?",
];

const CLEAR_DRAFT: [&str; 3] = [
    "DELETE FROM post_tags WHERE post_id = ?",
    "DELETE FROM post_translations WHERE post_id = ?",
    "DELETE FROM assets WHERE post_id = ?",
];

const COPY_PUBLISHED_TO_DRAFT: [&str; 4] = [
    "INSERT INTO post_tags (post_id, tag)
     SELECT post_id, tag FROM published_tags WHERE post_id = ?",
    "INSERT INTO post_translations (post_id, language, title, description, source, updated_at)
     SELECT post_id, language, title, description, source, updated_at
     FROM published_translations WHERE post_id = ?",
    "INSERT INTO renders
         (post_id, language, html, renderer_version, input_hash, warnings, rendered_at)
     SELECT post_id, language, html, renderer_version, input_hash, warnings, rendered_at
     FROM published_renders WHERE post_id = ?",
    "INSERT INTO assets (post_id, path, content, content_type, content_hash, updated_at)
     SELECT post_id, path, content, content_type, content_hash, updated_at
     FROM published_assets WHERE post_id = ?",
];

/// Replaces the published copy with the working copy as it stands in `tx`.
/// Call after the revision bump so the copy carries the promoting revision.
pub(super) async fn promote_draft(tx: &mut Tx<'_>, post_id: &str) -> Result<(), StoreError> {
    drop_published_copy(tx, post_id).await?;
    run_each(tx, &COPY_DRAFT_TO_PUBLISHED, post_id).await
}

pub(super) async fn drop_published_copy(tx: &mut Tx<'_>, post_id: &str) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM published_posts WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn run_each(
    tx: &mut Tx<'_>,
    statements: &[&'static str],
    post_id: &str,
) -> Result<(), StoreError> {
    for statement in statements {
        sqlx::query(*statement)
            .bind(post_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

fn row_to_asset(row: &SqliteRow) -> Result<Asset, StoreError> {
    Ok(Asset {
        path: row.get("path"),
        content: row.get("content"),
        content_type: row.get("content_type"),
        content_hash: row.get("content_hash"),
        updated_at: parse_timestamp(row.get("updated_at"))?,
    })
}

impl Store {
    pub async fn get_published(&self, slug: &Slug) -> Result<Option<PublishedPost>, StoreError> {
        let started = Instant::now();
        let result = async {
            let row = sqlx::query(
                "SELECT p.id, p.slug FROM posts p
                 JOIN published_posts pp ON pp.post_id = p.id
                 WHERE p.slug = ?",
            )
            .bind(slug.as_str())
            .fetch_optional(self.pool())
            .await?;
            match row {
                Some(row) => self.load_published_post(&row).await,
                None => Ok(None),
            }
        }
        .await;
        record_store(StoreOperation::GetPublished, &result, started.elapsed());
        result
    }

    pub async fn list_published(
        &self,
        filter: PublishedFilter,
    ) -> Result<Vec<PublishedPost>, StoreError> {
        let started = Instant::now();
        let result = async {
            let rows = sqlx::query(
                "SELECT p.id, p.slug FROM posts p
                 JOIN published_posts pp ON pp.post_id = p.id
                 WHERE ?1 IS NULL OR EXISTS (
                     SELECT 1 FROM published_tags t WHERE t.post_id = p.id AND t.tag = ?1
                 )
                 ORDER BY pp.published_at IS NULL, pp.published_at DESC, p.created_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .bind(filter.tag.as_deref())
            .bind(filter.limit)
            .bind(filter.offset)
            .fetch_all(self.pool())
            .await?;
            let mut posts = Vec::with_capacity(rows.len());
            for row in &rows {
                posts.extend(self.load_published_post(row).await?);
            }
            Ok(posts)
        }
        .await;
        record_store(StoreOperation::ListPublished, &result, started.elapsed());
        result
    }

    /// Lists published posts without their sources, renders or assets, in
    /// the same order and under the same filter as `list_published`.
    pub async fn list_published_summaries(
        &self,
        filter: PublishedFilter,
    ) -> Result<Vec<PublishedSummary>, StoreError> {
        let started = Instant::now();
        let result = async {
            // One read transaction, so the three queries see the same snapshot.
            let mut tx = self.pool().begin().await?;
            let rows = sqlx::query(
                "SELECT p.id, p.slug, pp.default_language, pp.published_at FROM posts p
                 JOIN published_posts pp ON pp.post_id = p.id
                 WHERE ?1 IS NULL OR EXISTS (
                     SELECT 1 FROM published_tags t WHERE t.post_id = p.id AND t.tag = ?1
                 )
                 ORDER BY pp.published_at IS NULL, pp.published_at DESC, p.created_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .bind(filter.tag.as_deref())
            .bind(filter.limit)
            .bind(filter.offset)
            .fetch_all(&mut *tx)
            .await?;
            let ids = serde_json::to_string(
                &rows
                    .iter()
                    .map(|row| row.get::<String, _>("id"))
                    .collect::<Vec<_>>(),
            )
            .map_err(|e| StoreError::Constraint(e.to_string()))?;

            let mut tags: HashMap<String, Vec<String>> = HashMap::new();
            for row in sqlx::query(
                "SELECT post_id, tag FROM published_tags
                 WHERE post_id IN (SELECT value FROM json_each(?))
                 ORDER BY post_id, tag",
            )
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?
            {
                tags.entry(row.get("post_id"))
                    .or_default()
                    .push(row.get("tag"));
            }

            let mut translations: HashMap<String, Vec<TranslationSummary>> = HashMap::new();
            for row in sqlx::query(
                "SELECT post_id, language, title, description FROM published_translations
                 WHERE post_id IN (SELECT value FROM json_each(?))
                 ORDER BY post_id, language",
            )
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?
            {
                translations
                    .entry(row.get("post_id"))
                    .or_default()
                    .push(TranslationSummary {
                        language: parse_language(row.get("language"))?,
                        title: row.get("title"),
                        description: row.get("description"),
                    });
            }
            tx.commit().await?;

            rows.iter()
                .map(|row| {
                    let id: String = row.get("id");
                    let published_at: Option<String> = row.get("published_at");
                    Ok(PublishedSummary {
                        id: PostId::parse(&id)
                            .map_err(|e| StoreError::Constraint(e.to_string()))?,
                        slug: Slug::parse(row.get::<String, _>("slug").as_str())
                            .map_err(|e| StoreError::Constraint(e.to_string()))?,
                        default_language: parse_language(row.get("default_language"))?,
                        tags: tags.remove(&id).unwrap_or_default(),
                        published_at: published_at.map(parse_timestamp).transpose()?,
                        translations: translations.remove(&id).unwrap_or_default(),
                    })
                })
                .collect()
        }
        .await;
        record_store(
            StoreOperation::ListPublishedSummaries,
            &result,
            started.elapsed(),
        );
        result
    }

    async fn load_published_post(
        &self,
        row: &SqliteRow,
    ) -> Result<Option<PublishedPost>, StoreError> {
        let id: String = row.get("id");
        let Some(copy) = self.load_published_copy(&id).await? else {
            return Ok(None);
        };
        Ok(Some(PublishedPost {
            id: PostId::parse(&id).map_err(|e| StoreError::Constraint(e.to_string()))?,
            slug: Slug::parse(row.get::<String, _>("slug").as_str())
                .map_err(|e| StoreError::Constraint(e.to_string()))?,
            copy,
        }))
    }

    pub async fn get_published_asset(
        &self,
        slug: &Slug,
        path: &str,
    ) -> Result<Option<Asset>, StoreError> {
        let started = Instant::now();
        let result = async {
            sqlx::query(
                "SELECT a.path, a.content, a.content_type, a.content_hash, a.updated_at
                 FROM published_assets a JOIN posts p ON p.id = a.post_id
                 WHERE p.slug = ? AND a.path = ?",
            )
            .bind(slug.as_str())
            .bind(path)
            .fetch_optional(self.pool())
            .await?
            .as_ref()
            .map(row_to_asset)
            .transpose()
        }
        .await;
        record_store(
            StoreOperation::GetPublishedAsset,
            &result,
            started.elapsed(),
        );
        result
    }

    /// The published asset's type and content hash, without its content.
    pub async fn get_published_asset_ref(
        &self,
        slug: &Slug,
        path: &str,
    ) -> Result<Option<AssetRef>, StoreError> {
        let started = Instant::now();
        let result = async {
            Ok(sqlx::query(
                "SELECT a.path, a.content_type, a.content_hash
                 FROM published_assets a JOIN posts p ON p.id = a.post_id
                 WHERE p.slug = ? AND a.path = ?",
            )
            .bind(slug.as_str())
            .bind(path)
            .fetch_optional(self.pool())
            .await?
            .map(|row| AssetRef {
                path: row.get("path"),
                content_type: row.get("content_type"),
                content_hash: row.get("content_hash"),
            }))
        }
        .await;
        record_store(
            StoreOperation::GetPublishedAssetRef,
            &result,
            started.elapsed(),
        );
        result
    }

    pub async fn get_published_assets(&self, slug: &Slug) -> Result<Vec<Asset>, StoreError> {
        let started = Instant::now();
        let result = async {
            sqlx::query(
                "SELECT a.path, a.content, a.content_type, a.content_hash, a.updated_at
                 FROM published_assets a JOIN posts p ON p.id = a.post_id
                 WHERE p.slug = ? ORDER BY a.path",
            )
            .bind(slug.as_str())
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(row_to_asset)
            .collect()
        }
        .await;
        record_store(
            StoreOperation::GetPublishedAssets,
            &result,
            started.elapsed(),
        );
        result
    }

    /// Replaces one render of the published copy, provided the copy is still
    /// the one promoted at `snapshot`; returns whether the artifact was stored.
    pub async fn replace_published_render(
        &self,
        id: &PostId,
        language: &Language,
        snapshot: Revision,
        artifact: RenderArtifact,
    ) -> Result<bool, StoreError> {
        let started = Instant::now();
        let result = async {
            let warnings = serde_json::to_string(&artifact.warnings)
                .map_err(|e| StoreError::Constraint(e.to_string()))?;
            let stored = sqlx::query(
                "INSERT INTO published_renders
                     (post_id, language, html, renderer_version, input_hash, warnings, rendered_at)
                 SELECT t.post_id, t.language, ?3, ?4, ?5, ?6, ?7
                 FROM published_translations t
                 JOIN published_posts p ON p.post_id = t.post_id
                 WHERE t.post_id = ?1 AND t.language = ?2 AND p.revision = ?8
                 ON CONFLICT (post_id, language) DO UPDATE
                 SET html = excluded.html, renderer_version = excluded.renderer_version,
                     input_hash = excluded.input_hash, warnings = excluded.warnings,
                     rendered_at = excluded.rendered_at",
            )
            .bind(id.to_string())
            .bind(language.as_str())
            .bind(&artifact.html)
            .bind(&artifact.renderer_version)
            .bind(&artifact.input_hash)
            .bind(&warnings)
            .bind(artifact.rendered_at.to_string())
            .bind(snapshot.0)
            .execute(self.pool())
            .await?;
            Ok(stored.rows_affected() > 0)
        }
        .await;
        record_store(
            StoreOperation::ReplacePublishedRender,
            &result,
            started.elapsed(),
        );
        result
    }

    /// Resets the working copy to the published copy, renders included.
    pub async fn discard_draft(
        &self,
        slug: &Slug,
        expected: Revision,
    ) -> Result<PostRecord, StoreError> {
        let started = Instant::now();
        let result = async {
            let mut tx = self.begin_write().await?;
            let locked = lock_post(&mut tx, slug, expected).await?;
            let restored = sqlx::query(
                "UPDATE posts
                 SET default_language = pp.default_language, published_at = pp.published_at
                 FROM published_posts pp
                 WHERE pp.post_id = posts.id AND posts.id = ?",
            )
            .bind(&locked.id)
            .execute(&mut *tx)
            .await?;
            if restored.rows_affected() == 0 {
                return Err(StoreError::NotPublished);
            }
            run_each(&mut tx, &CLEAR_DRAFT, &locked.id).await?;
            run_each(&mut tx, &COPY_PUBLISHED_TO_DRAFT, &locked.id).await?;
            bump_revision(&mut tx, &locked.id).await?;
            tx.commit().await?;
            self.fetch_record_by_id(&locked.id).await
        }
        .await;
        record_store(StoreOperation::DiscardDraft, &result, started.elapsed());
        result
    }
}
