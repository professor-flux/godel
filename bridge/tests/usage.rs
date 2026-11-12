//! opencode's usage, read from what its plugin sends.

use bridge::Usage;
use serde_json::json;

#[test]
fn opencode_usage_has_no_plan_limits() {
    let usage = Usage::read_sent(&json!({"cost_usd": 0.25, "context_pct": 40.0}));
    assert_eq!(
        usage,
        Usage {
            cost_usd: Some(0.25),
            context_pct: Some(40.0),
            limit_5h: None,
            limit_week: None,
        }
    );
    assert_eq!(Usage::read_sent(&json!({})), Usage::default());
}
