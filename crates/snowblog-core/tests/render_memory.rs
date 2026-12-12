#![cfg(target_os = "linux")]

use std::fmt::Write;
use std::path::{Path, PathBuf};

use snowblog_core::render::{RenderInput, RenderLimits, RenderOutcome, Renderer};

const WARM_UP_RENDERS: usize = 40;
const MEASURED_RENDERS: usize = 260;
const PARAGRAPHS_PER_DRAFT: usize = 150;
const MAX_GROWTH_KIB: u64 = 48 * 1024;

fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/packages")
}

fn resident_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .expect("process status")
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kib| kib.parse().ok())
        .expect("VmRSS in process status")
}

fn draft(revision: usize) -> String {
    (0..PARAGRAPHS_PER_DRAFT).fold(format!("= Draft {revision}\n\n"), |mut source, index| {
        writeln!(
            source,
            "Paragraph {index} of draft {revision} with *strong* and _emphasised_ words, \
             a #link(\"https://example.com/{revision}/{index}\")[link], \
             and the sum $x_{index} + y_{revision} = z$.\n"
        )
        .expect("write to string");
        source
    })
}

async fn render_drafts(renderer: &Renderer, revisions: std::ops::Range<usize>) {
    for revision in revisions {
        let outcome = renderer
            .render(RenderInput {
                source: draft(revision),
                ..Default::default()
            })
            .await;
        assert!(
            matches!(outcome, RenderOutcome::Success { .. }),
            "draft {revision} failed: {outcome:?}"
        );
    }
}

#[tokio::test]
async fn repeated_previews_do_not_grow_memory_without_bound() {
    let renderer = Renderer::new(package_root(), Vec::new(), RenderLimits::default());

    render_drafts(&renderer, 0..WARM_UP_RENDERS).await;
    let baseline = resident_kib();
    render_drafts(
        &renderer,
        WARM_UP_RENDERS..WARM_UP_RENDERS + MEASURED_RENDERS,
    )
    .await;
    let growth = resident_kib().saturating_sub(baseline);

    assert!(
        growth < MAX_GROWTH_KIB,
        "{MEASURED_RENDERS} renders grew resident memory by {growth} KiB \
         (limit {MAX_GROWTH_KIB} KiB)"
    );
}
