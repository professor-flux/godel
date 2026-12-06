//! The mux core: views, the access rule and the layout rule. See `mux/docs/design.md`.

mod activity;
mod arrange;
mod calls;
mod layout;
mod order;
mod port;
mod resize;
mod view;

pub use activity::{Activity, SPIN_MS, SPINNER, is_news, standing};
pub use arrange::{
    Arrangement, Direction, Float, Split, Weight, adopt, beside, check, float, hide, move_pane,
    nudge, seat, settle, tile,
};
pub use calls::{describe, topic};
pub use layout::{Area, Layout, MIN_COLS, MIN_ROWS, layout};
pub use order::Ordered;
pub use port::{Failed, Kept, Views};
pub use resize::{Edge, Sides, drag, edges, resize, stretch};
pub use view::{Change, Name, Refused, Tab, View, apply, see};
