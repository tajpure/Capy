//! Fixed-size, process-local aggregates. Never accept user strings as labels.
use serde::Serialize;
use std::time::Instant;

#[derive(Default, Serialize)]
pub struct Stage {
    pub(super) calls: u64,
    total_us: u64,
    max_us: u64,
    // <1, <5, <20, <100, <500 and >=500 ms.
    buckets: [u64; 6],
}
impl Stage {
    pub fn elapsed(&mut self, start: Instant) {
        self.observe(start.elapsed().as_micros() as u64);
    }
    pub fn observe(&mut self, micros: u64) {
        self.calls += 1;
        self.total_us += micros;
        self.max_us = self.max_us.max(micros);
        self.buckets[[1000, 5000, 20000, 100000, 500000].partition_point(|v| *v <= micros)] += 1;
    }
}

#[derive(Default, Serialize)]
pub struct CaptureMetrics {
    pub wakeups: u64,
    pub ticks: u64,
    pub idle: u64,
    pub blocked: u64,
    pub backoffs: u64,
    pub unchanged: u64,
    pub failed: u64,
    pub no_text: u64,
    pub permission_denied: u64,
    pub ax_hits: u64,
    pub ax_timeouts: u64,
    pub ax_layout_changes: u64,
    pub region_ocr_hits: u64,
    pub region_ocr_fallbacks: u64,
    pub scope_skips: u64,
    pub light_state: Stage,
    pub window: Stage,
    pub browser: Stage,
    pub ax: Stage,
    pub capture: Stage,
    pub screenshot: Stage,
    pub diff: Stage,
    pub vision: Stage,
    pub encoding: Stage,
    pub clean: Stage,
    pub commit: Stage,
}
