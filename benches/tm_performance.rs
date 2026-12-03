#![cfg(unix)]

use rustybench::{Bencher, black_box};
use tm::RenderBenchmark;

const FRAME_BUDGET: std::time::Duration = std::time::Duration::from_millis(16);
const FRAME_BYTES_BUDGET: usize = 32 * 1024;

fn assert_frame_budget(frame: &[u8], started: std::time::Instant, label: &str) {
    let elapsed = started.elapsed();
    assert!(
        elapsed <= FRAME_BUDGET,
        "{label} exceeded {FRAME_BUDGET:?}: {elapsed:?}"
    );
    assert!(
        frame.len() <= FRAME_BYTES_BUDGET,
        "{label} exceeded {FRAME_BYTES_BUDGET} output bytes: {}",
        frame.len()
    );
}

#[rustybench::bench(
    name = "render_80x24_1_pane",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn render_80x24_1_pane(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(80, 24, 1);
    bencher.bench_local(|| {
        let started = std::time::Instant::now();
        let frame = fixture.render_frame();
        assert_frame_budget(&frame, started, "80x24 render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "render_80x24_2_panes",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn render_80x24_2_panes(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(80, 24, 2);
    bencher.bench_local(|| {
        let started = std::time::Instant::now();
        let frame = fixture.render_frame();
        assert_frame_budget(&frame, started, "80x24 two-pane render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "render_120x40_4_panes",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn render_120x40_4_panes(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(120, 40, 4);
    bencher.bench_local(|| {
        let started = std::time::Instant::now();
        let frame = fixture.render_frame();
        assert_frame_budget(&frame, started, "120x40 four-pane render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "attached_delta_120x40_4_panes",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn attached_delta_120x40_4_panes(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(120, 40, 4);
    // Prime the client-side terminal model; the measured iterations are the
    // steady-state incremental path used after the initial full frame.
    let started = std::time::Instant::now();
    let initial = fixture.render_delta_frame();
    assert_frame_budget(&initial, started, "120x40 initial attached render");
    bencher.bench_local(|| {
        let started = std::time::Instant::now();
        let frame = fixture.render_delta_frame();
        assert_frame_budget(&frame, started, "120x40 incremental render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "attached_changed_delta_120x40_4_panes",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn attached_changed_delta_120x40_4_panes(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(120, 40, 4);
    fixture.render_delta_frame();
    let mut byte = b'A';
    bencher.bench_local(|| {
        fixture.update_pane(byte);
        byte ^= 3;
        let started = std::time::Instant::now();
        let frame = fixture.render_delta_frame();
        assert!(!frame.is_empty());
        assert_frame_budget(&frame, started, "120x40 changed attached render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "attached_bell_sync_120x40_4_panes",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn attached_bell_sync_120x40_4_panes(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(120, 40, 4);
    fixture.render_delta_frame();
    bencher.bench_local(|| {
        fixture.ring_bell();
        let started = std::time::Instant::now();
        let frame = fixture.render_delta_frame();
        assert!(frame.starts_with(b"\x1b[?2026h"));
        assert!(frame.ends_with(b"\x1b[?2026l"));
        assert_eq!(frame.iter().filter(|byte| **byte == 7).count(), 1);
        assert_frame_budget(&frame, started, "120x40 synchronized bell render");
        black_box(frame);
    });
}

#[rustybench::bench(
    name = "copy_mode_80x24_10000_history_rows",
    sample_count = 20,
    sample_size = 10,
    threads = false
)]
fn copy_mode_80x24_10000_history_rows(bencher: Bencher) {
    let mut fixture = RenderBenchmark::new(80, 24, 1);
    fixture.enter_copy_mode_with_history(10_000);
    bencher.bench_local(|| {
        let started = std::time::Instant::now();
        let frame = fixture.render_frame();
        assert_frame_budget(&frame, started, "copy mode render with 10000 history rows");
        black_box(frame);
    });
}

fn main() {
    rustybench::main();
}
