//! The clock port, on the system wall clock.

use std::time::{SystemTime, UNIX_EPOCH};

use hub::{Clock, Failure, Time};

/// The system's wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Result<Time, Failure> {
        let out_of_range = |_| Failure("the clock is out of the range of a time".into());
        let nanos = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since) => i64::try_from(since.as_nanos()).map_err(out_of_range)?,
            Err(before) => i64::try_from(before.duration().as_nanos())
                .map(|n| -n)
                .map_err(out_of_range)?,
        };
        Ok(Time(nanos))
    }
}
