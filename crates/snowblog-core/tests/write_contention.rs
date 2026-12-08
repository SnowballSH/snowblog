use snowblog_core::domain::{Language, Revision, Slug};
use snowblog_core::store::{NewPost, Store, StoreError, TranslationInput};
use tempfile::TempDir;

const WRITERS: usize = 6;
const SAVES_PER_WRITER: usize = 40;

async fn save_repeatedly(store: Store, slug: Slug) -> Result<Revision, StoreError> {
    let mut revision = store
        .create_post(NewPost {
            slug: slug.clone(),
            default_language: Language::parse("en").unwrap(),
            tags: Vec::new(),
            published_at: None,
        })
        .await?
        .post
        .revision;
    for round in 0..SAVES_PER_WRITER {
        let input = TranslationInput {
            language: Language::parse("en").unwrap(),
            title: format!("Round {round}"),
            description: String::new(),
            source: format!("= Round {round}"),
        };
        revision = store
            .upsert_translation(&slug, revision, input)
            .await?
            .post
            .revision;
    }
    Ok(revision)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_writers_queue_instead_of_failing() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(&dir.path().join("contended.db")).await.unwrap();

    let writers: Vec<_> = (0..WRITERS)
        .map(|writer| {
            let slug = Slug::parse(&format!("writer_{writer}")).unwrap();
            tokio::spawn(save_repeatedly(store.clone(), slug))
        })
        .collect();

    for writer in writers {
        let last = writer
            .await
            .unwrap()
            .expect("a writer that overlaps another waits for it");
        assert_eq!(last, Revision(1 + SAVES_PER_WRITER as i64));
    }
}
