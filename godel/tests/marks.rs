//! The view's marks read what the bridge publishes: every `status` the bridge
//! writes reads, in the mux, as the activity it means.

#![allow(clippy::unwrap_used)]

use bridge::{Mark, Status};
use mux::Activity;

#[test]
fn every_bridge_status_reads_as_its_activity() {
    for (status, activity) in [
        (Status::Idle, Some(Activity::Idle)),
        (Status::Working { worked: false }, Some(Activity::Working)),
        (Status::Working { worked: true }, Some(Activity::Working)),
        (
            Status::Waiting {
                waiting_on: "Bash".into(),
                worked: true,
            },
            Some(Activity::Waiting),
        ),
        (Status::Done { report: Mark::Ok }, Some(Activity::Done)),
        (
            Status::Done {
                report: Mark::Missing,
            },
            Some(Activity::Done),
        ),
        (Status::Failed, Some(Activity::Failed)),
        (Status::Ended, None),
    ] {
        // Every variant is named here, so a new one fails to build until it is.
        match &status {
            Status::Idle
            | Status::Working { .. }
            | Status::Waiting { .. }
            | Status::Done { .. }
            | Status::Failed
            | Status::Ended => {}
        }
        let published = serde_json::to_value(&status).unwrap();
        assert_eq!(Activity::read(&published), activity, "{published}");
    }
}
