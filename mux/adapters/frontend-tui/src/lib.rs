//! The terminal frontend: `step` turns what the user and the daemons send into
//! a new model and the effects the edges carry out, and the encoder turns a key
//! press and a paste into bytes for a pane's process. `logic` is pure; it does
//! no I/O. `run` is the edges: the terminal, the daemons and the clock.

pub mod logic;
pub mod run;
pub mod terminal;

pub use logic::draw::draw;
pub use logic::encode::{Modes, encode_key, encode_mouse, encode_paste};
pub use logic::form::{
    Choice, Form, FormField, FormKind, expand, folder_choices, folder_missing, session_name,
};
pub use logic::model::{
    Agent, Effect, Field, Held, Input, Mode, Model, Op, PANEL_WIDTH, PREFIX, Pane, PaneState,
    Panel, Reply, SCROLLBACK, Selection, TermSize,
};
pub use logic::step::{start, step};
pub use mux::Activity;
pub use run::run;
