//! Action settling: wait until a window's accessibility tree stops changing for
//! `quiet_ms` (or `max_ms` elapses). Port of src/daemon/settle.js.
use serde::Serialize;

use crate::backends::Backend;
use crate::error::ComputerUseResult;
use crate::util::now_ms;

#[derive(Clone, Copy, Debug)]
pub struct SettleOpts {
    pub max_ms: u64,
    pub quiet_ms: u64,
    pub poll_ms: u64,
}

impl Default for SettleOpts {
    fn default() -> Self {
        SettleOpts { max_ms: 4000, quiet_ms: 250, poll_ms: 120 }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SettleResult {
    pub settled: bool,
    pub waited_ms: u64,
    pub polls: u64,
    pub hash: Option<String>,
}

pub fn sleep_ms(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}

pub fn wait_for_settle(backend: &dyn Backend, window_id: Option<i64>, opts: SettleOpts) -> ComputerUseResult<SettleResult> {
    let t0 = now_ms();
    let mut last: Option<String> = None;
    let mut last_change = t0;
    let mut polls = 0u64;
    let mut poll_cost: f64 = 0.0;
    while now_ms() - t0 <= opts.max_ms as i64 {
        let p0 = now_ms();
        let st = backend.get_window_state(window_id, false, None, false)?;
        let cost = (now_ms() - p0) as f64;
        // EWMA of poll latency; sleep overlap only removes dead time, never an observation.
        poll_cost = if polls == 0 { cost } else { poll_cost + (cost - poll_cost) / 2.0 };
        polls += 1;
        let h = st.ax.hash;
        if last.as_deref() != Some(h.as_str()) {
            last = Some(h.clone());
            last_change = now_ms();
        }
        let stable_for = now_ms() - last_change;
        if stable_for >= opts.quiet_ms as i64 {
            return Ok(SettleResult { settled: true, waited_ms: (now_ms() - t0).max(0) as u64, polls, hash: Some(h) });
        }
        // JS: Math.max(1, Math.min(poll_ms, remaining - pollCost)) — start the last
        // sleep one poll-cost early so the confirming poll completes at the boundary.
        let remaining = (opts.quiet_ms as i64 - stable_for) as f64;
        let wait = 1.0f64.max((opts.poll_ms as f64).min(remaining - poll_cost));
        sleep_ms(wait.round() as u64);
    }
    Ok(SettleResult { settled: false, waited_ms: (now_ms() - t0).max(0) as u64, polls, hash: last })
}
