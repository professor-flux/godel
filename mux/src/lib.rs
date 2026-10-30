//! The mux core: views, the access rule and the layout rule. See `mux/docs/design.md`.

mod calls;
mod layout;
mod port;
mod view;

pub use calls::{describe, topic};
pub use layout::{Area, Layout, MIN_COLS, MIN_ROWS, layout};
pub use port::{Failed, Kept, Views};
pub use view::{Change, Name, Refused, View, apply, see};
