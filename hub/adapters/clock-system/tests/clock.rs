//! `hub-clock-system` gives the wall clock as a `Time`.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hub::Clock;
use hub_clock_system::SystemClock;

#[test]
fn now_is_the_wall_clock_in_nanoseconds() {
    let nanos = |d: Duration| i64::try_from(d.as_nanos()).unwrap();
    let before = nanos(SystemTime::now().duration_since(UNIX_EPOCH).unwrap());
    let now = SystemClock.now().unwrap();
    let after = nanos(SystemTime::now().duration_since(UNIX_EPOCH).unwrap());
    assert!(before <= now.0 && now.0 <= after, "{now:?}");
}
