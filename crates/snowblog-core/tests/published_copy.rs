use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::Timestamp;
use snowblog_core::domain::{Language, PostStatus, Revision, Slug};
use snowblog_core::render::{RenderLimits, Renderer};
use snowblog_core::service::{
    BlogService, Freshness, PostCopy, RerenderOutcome, RerenderScope, ServiceError,
};
use snowblog_core::store::{
    AssetInput, DraftChanges, NewPost, PostPatch, PostRecord, PublishedFilter, PublishedPost,
    PublishedSummary, RenderArtifact, Store, StoreError, TranslationInput,
};

fn slug(s: &str) -> Slug {
    Slug::parse(s).unwrap()
}

fn lang(s: &str) -> Language {
    Language::parse(s).unwrap()
}

fn translation(language: &str, title: &str, source: &str) -> TranslationInput {
    TranslationInput {
        language: lang(language),
        title: title.to_string(),
        description: format!("About {title}"),
        source: source.to_string(),
    }
}

fn asset(path: &str, content: &[u8]) -> AssetInput {
    AssetInput {
        path: path.to_string(),
        content: content.to_vec(),
        content_type: "image/png".to_string(),
    }
}

fn artifact(html: &str) -> RenderArtifact {
    RenderArtifact {
        html: html.to_string(),
        renderer_version: "0.15.1".to_string(),
        input_hash: format!("hash of {html}"),
        warnings: Vec::new(),
        rendered_at: Timestamp::now(),
    }
}

fn snapshot(post: &PublishedPost) -> String {
    format!("{post:#?}")
}

/// A published post with two rendered translations, tags and one asset.
async fn published_post(store: &Store, name: &str) -> PostRecord {
    let s = slug(name);
    let created = store
        .create_post(NewPost {
            slug: s.clone(),
            default_language: lang("en"),
            tags: vec!["math".into(), "typst".into()],
            published_at: None,
        })
        .await
        .unwrap();
    store
        .upsert_translation(&s, Revision(1), translation("en", "Live", "= Live"))
        .await
        .unwrap();
    store
        .upsert_translation(&s, Revision(2), translation("zh", "线上", "= 线上"))
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(3), asset("pic.png", b"live pixels"))
        .await
        .unwrap();
    for language in ["en", "zh"] {
        assert!(
            store
                .replace_render(
                    &created.post.id,
                    &lang(language),
                    Revision(4),
                    artifact(&format!("<p>live {language}</p>")),
                )
                .await
                .unwrap()
        );
    }
    store
        .set_status(
            &s,
            Revision(4),
            PostStatus::Published,
            Some(Timestamp::now()),
        )
        .await
        .unwrap()
}

async fn published(store: &Store, name: &str) -> PublishedPost {
    store.get_published(&slug(name)).await.unwrap().unwrap()
}

#[tokio::test]
async fn publish_promotes_the_working_copy_at_the_publishing_revision() {
    let store = Store::in_memory().await.unwrap();
    let record = published_post(&store, "promoted").await;

    assert_eq!(record.post.status, PostStatus::Published);
    assert_eq!(record.post.revision, Revision(5));
    let copy = record.published.as_ref().expect("publish keeps a copy");
    assert_eq!(copy.revision, Revision(5));
    assert_eq!(copy.default_language, lang("en"));
    assert_eq!(copy.tags, vec!["math", "typst"]);
    assert_eq!(copy.published_at, record.post.published_at);
    assert_eq!(copy.translations.len(), 2);
    assert_eq!(copy.render(&lang("en")).unwrap().html, "<p>live en</p>");
    assert_eq!(copy.asset_manifest, record.asset_manifest);
    assert_eq!(record.unpublished_changes(), Some(DraftChanges::default()));

    let live = published(&store, "promoted").await;
    assert_eq!(live.id, record.post.id);
    assert_eq!(
        snapshot(&live),
        format!(
            "{:#?}",
            PublishedPost {
                id: record.post.id,
                slug: record.post.slug.clone(),
                copy: copy.clone(),
            }
        )
    );
}

#[tokio::test]
async fn every_draft_mutation_leaves_the_published_copy_untouched() {
    let store = Store::in_memory().await.unwrap();
    let record = published_post(&store, "stable").await;
    let s = slug("stable");
    let before = snapshot(&published(&store, "stable").await);
    let asset_before = store
        .get_published_asset(&s, "pic.png")
        .await
        .unwrap()
        .unwrap();

    store
        .upsert_translation(&s, Revision(5), translation("en", "Edited", "= Edited"))
        .await
        .unwrap();
    store
        .upsert_translation(&s, Revision(6), translation("fr", "Nouveau", "= Nouveau"))
        .await
        .unwrap();
    store
        .delete_translation(&s, Revision(7), &lang("zh"))
        .await
        .unwrap();
    store
        .update_post_meta(
            &s,
            Revision(8),
            PostPatch {
                slug: None,
                default_language: Some(lang("fr")),
                tags: Some(vec!["rewritten".into()]),
                published_at: Some(None),
            },
        )
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(9), asset("pic.png", b"draft pixels"))
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(10), asset("new.png", b"new"))
        .await
        .unwrap();
    store
        .delete_asset(&s, Revision(11), "pic.png")
        .await
        .unwrap();
    assert!(
        store
            .replace_render(
                &record.post.id,
                &lang("en"),
                Revision(12),
                artifact("<p>draft en</p>"),
            )
            .await
            .unwrap()
    );

    assert_eq!(snapshot(&published(&store, "stable").await), before);
    let asset_after = store
        .get_published_asset(&s, "pic.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(asset_after.content, asset_before.content);
    assert_eq!(asset_after.content_hash, asset_before.content_hash);
    assert!(
        store
            .get_published_asset(&s, "new.png")
            .await
            .unwrap()
            .is_none(),
        "a draft-only asset must not be publicly readable"
    );

    let draft = store.get_post(&s).await.unwrap().unwrap();
    assert_eq!(draft.translation(&lang("en")).unwrap().title, "Edited");
    assert_eq!(draft.render(&lang("en")).unwrap().html, "<p>draft en</p>");
    assert_eq!(
        draft.unpublished_changes(),
        Some(DraftChanges {
            metadata: true,
            translations: vec![lang("en"), lang("fr"), lang("zh")],
            assets: true,
        })
    );
}

#[tokio::test]
async fn republishing_replaces_the_published_copy_with_the_draft() {
    let store = Store::in_memory().await.unwrap();
    published_post(&store, "republished").await;
    let s = slug("republished");
    store
        .upsert_translation(&s, Revision(5), translation("en", "Second", "= Second"))
        .await
        .unwrap();
    store
        .delete_translation(&s, Revision(6), &lang("zh"))
        .await
        .unwrap();
    store
        .delete_asset(&s, Revision(7), "pic.png")
        .await
        .unwrap();

    let record = store
        .set_status(&s, Revision(8), PostStatus::Published, None)
        .await
        .unwrap();

    let live = published(&store, "republished").await;
    assert_eq!(live.copy.revision, Revision(9));
    assert_eq!(live.copy.translations.len(), 1);
    assert_eq!(live.copy.translation(&lang("en")).unwrap().title, "Second");
    assert!(live.copy.asset_manifest.is_empty());
    assert!(
        store
            .get_published_asset(&s, "pic.png")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(record.unpublished_changes(), Some(DraftChanges::default()));
}

#[tokio::test]
async fn unpublish_and_archive_remove_the_published_copy_and_keep_the_draft() {
    let store = Store::in_memory().await.unwrap();
    published_post(&store, "withdrawn").await;
    let s = slug("withdrawn");
    store
        .upsert_translation(&s, Revision(5), translation("en", "Kept", "= Kept"))
        .await
        .unwrap();

    let draft = store
        .set_status(&s, Revision(6), PostStatus::Draft, None)
        .await
        .unwrap();
    assert!(draft.published.is_none());
    assert_eq!(draft.unpublished_changes(), None);
    assert_eq!(draft.translation(&lang("en")).unwrap().title, "Kept");
    assert!(store.get_published(&s).await.unwrap().is_none());
    assert!(
        store
            .get_published_asset(&s, "pic.png")
            .await
            .unwrap()
            .is_none()
    );
    assert!(store.get_published_assets(&s).await.unwrap().is_empty());

    store
        .set_status(&s, Revision(7), PostStatus::Published, None)
        .await
        .unwrap();
    let archived = store
        .set_status(&s, Revision(8), PostStatus::Archived, None)
        .await
        .unwrap();
    assert!(archived.published.is_none());
    assert!(store.get_published(&s).await.unwrap().is_none());
}

#[tokio::test]
async fn discard_restores_the_working_copy_from_the_published_copy() {
    let store = Store::in_memory().await.unwrap();
    let original = published_post(&store, "discarded").await;
    let s = slug("discarded");
    let before = snapshot(&published(&store, "discarded").await);
    store
        .upsert_translation(&s, Revision(5), translation("en", "Scrapped", "= Scrapped"))
        .await
        .unwrap();
    store
        .upsert_translation(&s, Revision(6), translation("fr", "Extra", "= Extra"))
        .await
        .unwrap();
    store
        .update_post_meta(
            &s,
            Revision(7),
            PostPatch {
                slug: None,
                default_language: Some(lang("fr")),
                tags: Some(vec!["scrapped".into()]),
                published_at: Some(None),
            },
        )
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(8), asset("pic.png", b"scrapped pixels"))
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(9), asset("extra.png", b"extra"))
        .await
        .unwrap();

    let stale = store.discard_draft(&s, Revision(9)).await.unwrap_err();
    assert!(matches!(stale, StoreError::RevisionMismatch { .. }));

    let restored = store.discard_draft(&s, Revision(10)).await.unwrap();

    assert_eq!(restored.post.revision, Revision(11));
    assert_eq!(restored.post.status, PostStatus::Published);
    assert_eq!(restored.post.default_language, lang("en"));
    assert_eq!(restored.post.tags, original.post.tags);
    assert_eq!(restored.post.published_at, original.post.published_at);
    assert_eq!(
        format!("{:?}", restored.translations),
        format!("{:?}", original.translations)
    );
    assert_eq!(
        format!("{:?}", restored.renders),
        format!("{:?}", original.renders)
    );
    assert_eq!(restored.asset_manifest, original.asset_manifest);
    assert_eq!(
        store
            .get_asset(&s, "pic.png")
            .await
            .unwrap()
            .unwrap()
            .content,
        b"live pixels"
    );
    assert!(store.get_asset(&s, "extra.png").await.unwrap().is_none());
    assert_eq!(
        restored.unpublished_changes(),
        Some(DraftChanges::default())
    );
    assert_eq!(snapshot(&published(&store, "discarded").await), before);
}

#[tokio::test]
async fn discard_requires_a_published_copy() {
    let store = Store::in_memory().await.unwrap();
    let s = slug("never_published");
    store
        .create_post(NewPost {
            slug: s.clone(),
            default_language: lang("en"),
            tags: Vec::new(),
            published_at: None,
        })
        .await
        .unwrap();
    store
        .upsert_translation(&s, Revision(1), translation("en", "Draft", "= Draft"))
        .await
        .unwrap();

    let error = store.discard_draft(&s, Revision(2)).await.unwrap_err();

    assert!(matches!(error, StoreError::NotPublished));
    let record = store.get_post(&s).await.unwrap().unwrap();
    assert_eq!(
        record.post.revision,
        Revision(2),
        "a refused discard changes nothing"
    );
    assert_eq!(record.translations.len(), 1);
}

#[tokio::test]
async fn published_listing_orders_and_filters_by_published_metadata() {
    let store = Store::in_memory().await.unwrap();
    let day = |n: i64| Timestamp::from_second(1_780_000_000 + n * 86_400).unwrap();
    for (name, tags, published_at) in [
        ("older", vec!["math"], day(1)),
        ("newer", vec!["math", "typst"], day(2)),
    ] {
        let s = slug(name);
        store
            .create_post(NewPost {
                slug: s.clone(),
                default_language: lang("en"),
                tags: tags.into_iter().map(String::from).collect(),
                published_at: Some(published_at),
            })
            .await
            .unwrap();
        store
            .set_status(&s, Revision(1), PostStatus::Published, None)
            .await
            .unwrap();
    }
    store
        .create_post(NewPost {
            slug: slug("unpublished"),
            default_language: lang("en"),
            tags: vec!["math".into()],
            published_at: Some(day(3)),
        })
        .await
        .unwrap();

    store
        .update_post_meta(
            &slug("older"),
            Revision(2),
            PostPatch {
                slug: None,
                default_language: None,
                tags: Some(vec!["typst".into()]),
                published_at: Some(Some(day(9))),
            },
        )
        .await
        .unwrap();

    let slugs = |posts: Vec<PublishedPost>| -> Vec<String> {
        posts.iter().map(|post| post.slug.to_string()).collect()
    };
    let all = store
        .list_published(PublishedFilter::default())
        .await
        .unwrap();
    assert_eq!(slugs(all), ["newer", "older"]);
    let math = store
        .list_published(PublishedFilter {
            tag: Some("math".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(slugs(math), ["newer", "older"]);
    let typst = store
        .list_published(PublishedFilter {
            tag: Some("typst".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(slugs(typst), ["newer"]);
    let second_page = store
        .list_published(PublishedFilter {
            tag: None,
            limit: 1,
            offset: 1,
        })
        .await
        .unwrap();
    assert_eq!(slugs(second_page), ["older"]);

    for filter in [
        PublishedFilter::default(),
        PublishedFilter {
            tag: Some("typst".into()),
            ..Default::default()
        },
        PublishedFilter {
            tag: None,
            limit: 1,
            offset: 1,
        },
    ] {
        let whole: Vec<PublishedSummary> = store
            .list_published(filter.clone())
            .await
            .unwrap()
            .iter()
            .map(PublishedSummary::from)
            .collect();
        assert_eq!(store.list_published_summaries(filter).await.unwrap(), whole);
    }
}

#[tokio::test]
async fn summaries_and_asset_refs_describe_the_published_copy_not_the_draft() {
    let store = Store::in_memory().await.unwrap();
    published_post(&store, "summarised").await;
    let s = slug("summarised");
    store
        .upsert_translation(&s, Revision(5), translation("en", "Edited", "= Edited"))
        .await
        .unwrap();
    store
        .upsert_asset(&s, Revision(6), asset("pic.png", b"draft pixels"))
        .await
        .unwrap();

    let summaries = store
        .list_published_summaries(PublishedFilter::default())
        .await
        .unwrap();
    assert_eq!(
        summaries,
        [PublishedSummary::from(
            &published(&store, "summarised").await
        )]
    );
    let titles: Vec<(&str, &str)> = summaries[0]
        .translations
        .iter()
        .map(|t| (t.language.as_str(), t.title.as_str()))
        .collect();
    assert_eq!(titles, [("en", "Live"), ("zh", "线上")]);
    assert_eq!(summaries[0].tags, ["math", "typst"]);

    let live = store
        .get_published_asset(&s, "pic.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.content, b"live pixels");
    let asset_ref = store
        .get_published_asset_ref(&s, "pic.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            asset_ref.path,
            asset_ref.content_type,
            asset_ref.content_hash
        ),
        (live.path, live.content_type, live.content_hash)
    );
    assert!(
        store
            .get_published_asset_ref(&s, "missing.png")
            .await
            .unwrap()
            .is_none()
    );

    store
        .set_status(&s, Revision(7), PostStatus::Draft, None)
        .await
        .unwrap();
    assert!(
        store
            .get_published_asset_ref(&s, "pic.png")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .list_published_summaries(PublishedFilter::default())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn published_render_replacement_is_guarded_by_the_promoted_revision() {
    let store = Store::in_memory().await.unwrap();
    let record = published_post(&store, "guarded").await;
    let s = slug("guarded");
    let promoted = record.published.as_ref().unwrap().revision;

    assert!(
        !store
            .replace_published_render(
                &record.post.id,
                &lang("en"),
                Revision(promoted.0 - 1),
                artifact("<p>from an older copy</p>"),
            )
            .await
            .unwrap()
    );
    assert!(
        !store
            .replace_published_render(
                &record.post.id,
                &lang("fr"),
                promoted,
                artifact("<p>no such published translation</p>"),
            )
            .await
            .unwrap()
    );
    assert_eq!(
        published(&store, "guarded")
            .await
            .copy
            .render(&lang("en"))
            .unwrap()
            .html,
        "<p>live en</p>"
    );

    store
        .upsert_translation(&s, Revision(5), translation("en", "Edited", "= Edited"))
        .await
        .unwrap();
    assert!(
        store
            .replace_published_render(
                &record.post.id,
                &lang("en"),
                promoted,
                artifact("<p>recompiled en</p>"),
            )
            .await
            .unwrap(),
        "draft saves must not invalidate a published re-render"
    );
    let live = published(&store, "guarded").await;
    assert_eq!(
        live.copy.render(&lang("en")).unwrap().html,
        "<p>recompiled en</p>"
    );
    assert_eq!(
        store
            .get_post(&s)
            .await
            .unwrap()
            .unwrap()
            .render(&lang("en"))
            .unwrap()
            .html,
        "<p>live en</p>",
        "the working copy keeps its own render"
    );
}

#[tokio::test]
async fn deleting_a_post_removes_its_published_copy() {
    let store = Store::in_memory().await.unwrap();
    published_post(&store, "deleted").await;
    let s = slug("deleted");

    store.delete_post(&s, Revision(5)).await.unwrap();

    for table in [
        "published_posts",
        "published_tags",
        "published_translations",
        "published_renders",
        "published_assets",
    ] {
        let rows: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(rows, 0, "{table} kept rows of a deleted post");
    }
}

fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/packages")
}

async fn service() -> BlogService {
    let store = Store::in_memory().await.unwrap();
    let renderer = Arc::new(Renderer::new(
        package_root(),
        Vec::new(),
        RenderLimits::default(),
    ));
    BlogService::new(store, renderer, Some("/api/v1/posts/{slug}/assets/".into()))
}

fn png() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/blogs/assets/blue_square.png"),
    )
    .unwrap()
}

/// Publishes a post whose source embeds an asset, at revision 4.
async fn publish_through_service(service: &BlogService, name: &str) -> PostRecord {
    let s = slug(name);
    service
        .store()
        .create_post(NewPost {
            slug: s.clone(),
            default_language: lang("en"),
            tags: vec!["typst".into()],
            published_at: None,
        })
        .await
        .unwrap();
    service
        .save_asset(
            &s,
            Revision(1),
            AssetInput {
                path: "pic.png".into(),
                content: png(),
                content_type: "image/png".into(),
            },
        )
        .await
        .unwrap();
    service
        .save_translation(
            &s,
            Revision(2),
            translation("en", "Live", "= Live\n#image(\"pic.png\")"),
        )
        .await
        .unwrap();
    service.publish(&s, Revision(3)).await.unwrap()
}

#[tokio::test]
async fn saving_through_the_service_never_changes_the_published_copy() {
    let service = service().await;
    publish_through_service(&service, "service_stable").await;
    let s = slug("service_stable");
    let before = snapshot(&published(service.store(), "service_stable").await);

    let saved = service
        .save_translation(&s, Revision(4), translation("en", "Reworked", "= Reworked"))
        .await
        .unwrap();
    assert!(
        saved
            .record
            .render(&lang("en"))
            .unwrap()
            .html
            .contains("Reworked")
    );
    service
        .save_translation(
            &s,
            Revision(5),
            translation("zh", "新增", "#undefined_fn()"),
        )
        .await
        .unwrap();
    service
        .save_asset(
            &s,
            Revision(6),
            AssetInput {
                path: "pic.png".into(),
                content: b"not the published bytes".to_vec(),
                content_type: "image/png".into(),
            },
        )
        .await
        .unwrap();
    service
        .delete_asset(&s, Revision(7), "pic.png")
        .await
        .unwrap();

    assert_eq!(
        snapshot(&published(service.store(), "service_stable").await),
        before
    );
    assert_eq!(
        service
            .store()
            .get_published_asset(&s, "pic.png")
            .await
            .unwrap()
            .unwrap()
            .content,
        png()
    );
}

#[tokio::test]
async fn publish_gate_checks_the_working_copy_and_keeps_the_published_copy_when_blocked() {
    let service = service().await;
    publish_through_service(&service, "gated").await;
    let s = slug("gated");
    let before = snapshot(&published(service.store(), "gated").await);
    service
        .save_translation(
            &s,
            Revision(4),
            translation("en", "Broken", "#undefined_fn()"),
        )
        .await
        .unwrap();

    let blocked = service.publish(&s, Revision(5)).await.unwrap_err();

    match blocked {
        ServiceError::PublishBlocked(freshness) => {
            assert_eq!(freshness[0].freshness, Freshness::Stale);
        }
        other => panic!("expected a blocked publish, got {other:?}"),
    }
    assert_eq!(snapshot(&published(service.store(), "gated").await), before);

    service
        .save_translation(&s, Revision(5), translation("en", "Fixed", "= Fixed"))
        .await
        .unwrap();
    let record = service.publish(&s, Revision(6)).await.unwrap();

    let live = published(service.store(), "gated").await;
    assert_eq!(live.copy.revision, record.post.revision);
    assert_eq!(live.copy.translation(&lang("en")).unwrap().title, "Fixed");
    assert!(
        live.copy
            .render(&lang("en"))
            .unwrap()
            .html
            .contains("Fixed")
    );
}

#[tokio::test]
async fn preview_compiles_against_the_working_copy_assets() {
    let service = service().await;
    publish_through_service(&service, "previewed").await;
    let s = slug("previewed");
    service
        .delete_asset(&s, Revision(4), "pic.png")
        .await
        .unwrap();
    service
        .save_asset(
            &s,
            Revision(5),
            AssetInput {
                path: "draft_only.png".into(),
                content: png(),
                content_type: "image/png".into(),
            },
        )
        .await
        .unwrap();

    let draft_asset = service
        .preview(&s, "#image(\"draft_only.png\")".into())
        .await
        .unwrap();
    let published_asset = service
        .preview(&s, "#image(\"pic.png\")".into())
        .await
        .unwrap();

    assert!(matches!(
        draft_asset,
        snowblog_core::render::RenderOutcome::Success { .. }
    ));
    assert!(matches!(
        published_asset,
        snowblog_core::render::RenderOutcome::Failure { .. }
    ));
}

#[tokio::test]
async fn service_discard_returns_a_publishable_working_copy() {
    let service = service().await;
    let original = publish_through_service(&service, "service_discard").await;
    let s = slug("service_discard");
    service
        .save_translation(
            &s,
            Revision(4),
            translation("en", "Scrapped", "#undefined_fn()"),
        )
        .await
        .unwrap();
    service
        .delete_asset(&s, Revision(5), "pic.png")
        .await
        .unwrap();

    let restored = service.discard_draft(&s, Revision(6)).await.unwrap();

    assert_eq!(
        restored.translation(&lang("en")).unwrap().source,
        original.translation(&lang("en")).unwrap().source
    );
    assert_eq!(service.freshness(&restored)[0].freshness, Freshness::Fresh);
    assert_eq!(
        restored.unpublished_changes(),
        Some(DraftChanges::default())
    );
}

/// Marks a published render as produced by an older renderer.
async fn age_published_render(service: &BlogService, record: &PostRecord) {
    let copy = record.published.as_ref().unwrap();
    let render = copy.render(&lang("en")).unwrap();
    assert!(
        service
            .store()
            .replace_published_render(
                &record.post.id,
                &lang("en"),
                copy.revision,
                RenderArtifact {
                    html: "<p>old renderer output</p>".into(),
                    renderer_version: "0.0.1".into(),
                    input_hash: render.input_hash.clone(),
                    warnings: Vec::new(),
                    rendered_at: render.rendered_at,
                },
            )
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn rerender_refreshes_the_published_copy_from_its_own_source_and_assets() {
    let service = service().await;
    let record = publish_through_service(&service, "rerendered").await;
    let s = slug("rerendered");
    age_published_render(&service, &record).await;
    service
        .save_translation(
            &s,
            Revision(4),
            translation("en", "Unpublished", "= Unpublished"),
        )
        .await
        .unwrap();
    service
        .delete_asset(&s, Revision(5), "pic.png")
        .await
        .unwrap();
    let stale = service.store().get_post(&s).await.unwrap().unwrap();
    assert_eq!(
        service.published_freshness(&s, stale.published.as_ref().unwrap())[0].freshness,
        Freshness::Stale
    );

    let reports = service.rerender(RerenderScope::Stale).await.unwrap();

    let outcomes: Vec<(PostCopy, RerenderOutcome)> = reports
        .iter()
        .map(|report| (report.copy, report.outcome.clone()))
        .collect();
    assert_eq!(
        outcomes,
        [
            (PostCopy::Draft, RerenderOutcome::SkippedFresh),
            (PostCopy::Published, RerenderOutcome::Rerendered),
        ]
    );
    let after = service.store().get_post(&s).await.unwrap().unwrap();
    let copy = after.published.as_ref().unwrap();
    let live = copy.render(&lang("en")).unwrap();
    assert!(live.html.contains("Live"), "published source was not used");
    assert!(
        live.html.contains("/api/v1/posts/rerendered/assets/") && live.html.contains("pic.png"),
        "published assets were not used: {}",
        live.html
    );
    assert!(!live.html.contains("Unpublished"));
    assert_eq!(live.renderer_version, service.renderer().version());
    assert_eq!(
        service.published_freshness(&s, copy)[0].freshness,
        Freshness::Fresh
    );
    assert_eq!(copy.revision, record.post.revision);
    assert_eq!(after.translation(&lang("en")).unwrap().title, "Unpublished");
}

#[tokio::test]
async fn rerender_reuses_the_draft_render_when_both_copies_share_their_input() {
    let service = service().await;
    let record = publish_through_service(&service, "shared_input").await;
    let s = slug("shared_input");
    age_published_render(&service, &record).await;

    let reports = service.rerender(RerenderScope::Stale).await.unwrap();

    assert_eq!(reports[1].copy, PostCopy::Published);
    assert_eq!(reports[1].outcome, RerenderOutcome::Rerendered);
    let after = service.store().get_post(&s).await.unwrap().unwrap();
    assert_eq!(
        after
            .published
            .as_ref()
            .unwrap()
            .render(&lang("en"))
            .unwrap()
            .html,
        after.render(&lang("en")).unwrap().html
    );
}

#[tokio::test]
async fn switching_the_draft_default_to_an_unrendered_translation_leaves_public_reads_whole() {
    let service = service().await;
    let published = publish_through_service(&service, "default_switch").await;
    let s = published.post.slug.clone();
    let broken = service
        .save_translation(
            &s,
            published.post.revision,
            translation("fr", "Cassé", "#unknown-function()"),
        )
        .await
        .unwrap();
    assert!(broken.record.render(&lang("fr")).is_none());
    service
        .store()
        .update_post_meta(
            &s,
            broken.record.post.revision,
            PostPatch {
                default_language: Some(lang("fr")),
                ..PostPatch::default()
            },
        )
        .await
        .unwrap();

    let live = service.store().get_published(&s).await.unwrap().unwrap();
    assert_eq!(live.copy.default_language, lang("en"));
    assert!(live.copy.render(&live.copy.default_language).is_some());
    let record = service.store().get_post(&s).await.unwrap().unwrap();
    assert!(matches!(
        service.publish(&s, record.post.revision).await,
        Err(ServiceError::PublishBlocked(_))
    ));
}
