use std::time::{Duration, Instant};

/// Counters drained at log time cover several one-second caption updates.
pub(super) struct ReportWindow {
    start: Instant,
    frames: u64,
}

impl ReportWindow {
    pub(super) fn new(start: Instant) -> Self {
        Self { start, frames: 0 }
    }

    pub(super) fn record(&mut self, now: Instant, caption_frames: u32) -> Option<f64> {
        self.frames += u64::from(caption_frames);
        if now.duration_since(self.start) < Duration::from_secs(5) {
            return None;
        }
        self.start = now;
        Some(std::mem::take(&mut self.frames) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_counts_every_caption_and_resets_after_a_delayed_update() {
        let start = Instant::now();
        let mut window = ReportWindow::new(start);
        let mut record =
            |seconds, frames| window.record(start + Duration::from_secs(seconds), frames);
        for second in 1..5 {
            assert_eq!(record(second, 20), None);
        }
        assert_eq!(record(5, 20), Some(100.0));
        assert_eq!(record(6, 15), None);
        assert_eq!(record(9, 30), None);
        assert_eq!(record(11, 17), Some(62.0));
        assert_eq!(record(15, 40), None);
        assert_eq!(record(16, 12), Some(52.0));
    }
}
