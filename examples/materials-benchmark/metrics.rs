use std::time::Duration;

use serde::Serialize;

#[derive(Serialize)]
pub struct Distribution {
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
}

pub fn distribution(mut samples: Vec<u64>) -> Option<Distribution> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let percentile = |percentage: usize| samples[(samples.len() * percentage).div_ceil(100) - 1];
    Some(Distribution {
        p50: percentile(50),
        p95: percentile(95),
        p99: percentile(99),
    })
}

pub fn ns(duration: Duration) -> u64 {
    duration.as_nanos() as u64
}
