/**
 * Action settling: wait until a window's accessibility tree stops changing for
 * `quiet_ms` (or `max_ms` elapses). This is how Computer Use avoids acting on a
 * half-rendered UI — the same idea as the helper's action_settler.
 */
import { sleep, nowMs } from "../shared/util.js";

/**
 * @param {{backend: any, window_id?: number, max_ms?: number, quiet_ms?: number, poll_ms?: number}} args
 * @returns {Promise<{settled: boolean, waited_ms: number, polls: number, hash: string|null}>}
 */
export async function waitForSettle({ backend, window_id, max_ms = 4000, quiet_ms = 250, poll_ms = 120, now = nowMs, sleepFn = sleep }) {
  const t0 = now();
  let last = null;
  let lastChange = t0;
  let polls = 0;
  let pollCost = 0; // EWMA of how long one poll takes (ms)
  while (now() - t0 <= max_ms) {
    const p0 = now();
    const st = await backend.getWindowState({ window_id, include_screenshot: false });
    const cost = now() - p0;
    pollCost = polls === 0 ? cost : pollCost + (cost - pollCost) / 2;
    polls++;
    const h = st.ax.hash;
    if (h !== last) {
      last = h;
      lastChange = now();
    }
    const stableFor = now() - lastChange;
    if (stableFor >= quiet_ms) {
      return { settled: true, waited_ms: now() - t0, polls, hash: h };
    }
    // Sleep only until the quiet window can be satisfied (and at most poll_ms
    // between checks). A fixed poll_ms sleep rounds a stable window up to the
    // next multiple of poll_ms — e.g. 250 ms quiet with 120 ms polls took
    // ~360 ms before this.
    //
    // Start the last sleep one poll-cost earlier so the confirming poll
    // *completes* at the quiet boundary instead of *starting* there: with slow
    // helper IPC (10–100 ms per poll on native backends) that removes a whole
    // poll latency from every settle. The settle never returns before
    // `stableFor >= quiet_ms` has been observed on a completing poll.
    const remaining = quiet_ms - stableFor;
    await sleepFn(Math.max(1, Math.min(poll_ms, remaining - pollCost)));
  }
  return { settled: false, waited_ms: now() - t0, polls, hash: last };
}
