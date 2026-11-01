//! The mux's daemon: serves the core's calls over `wire-rpc-socket`. See
//! `mux/docs/design.md`.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use mux::{Arrangement, Change, Kept, Name, View, Views, apply, describe, see};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, mpsc};
use wire::{Describe, Fault, Kind, Path, decode};
use wire_rpc_socket::{Answer, Handler};

/// Items a watcher may be behind by before its stream ends.
const BEHIND: usize = 16;

type Sender = mpsc::Sender<Result<Value, Fault>>;

/// One view as the daemon holds it, behind the lock that orders calls on it.
#[derive(Default)]
struct Slot {
    /// `None` until a call loads it.
    view: Option<View>,
    /// Each watcher, with the caller it sees the view as.
    watchers: Vec<(Path, Sender)>,
}

/// The params of `view` and `watch`.
#[derive(Deserialize)]
struct Named {
    name: String,
}

/// The params of `open` and `close`.
#[derive(Deserialize)]
struct Targeted {
    name: String,
    tab: Path,
}

/// The params of `arrange`.
#[derive(Deserialize)]
struct Arranged {
    name: String,
    tab: Path,
    arrangement: Option<Arrangement>,
}

/// The mux's calls, served over the views `V` keeps.
pub struct Daemon<V: Views> {
    views: V,
    describe: Describe,
    slots: std::sync::Mutex<HashMap<Name, Arc<Mutex<Slot>>>>,
}

impl<V: Views> Daemon<V> {
    /// A daemon that keeps its views in `views`.
    pub fn new(views: V) -> Daemon<V> {
        Daemon {
            views,
            describe: describe(),
            slots: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn slot(&self, name: &Name) -> Arc<Mutex<Slot>> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(slots.entry(name.clone()).or_default())
    }

    /// The view held, loaded by the first call; a failed load holds nothing.
    async fn current(&self, name: &Name, slot: &mut Slot) -> Result<View, Fault> {
        if let Some(view) = &slot.view {
            return Ok(view.clone());
        }
        let view = match self.views.load(name).await {
            Ok(Kept::Found(view)) => view,
            Ok(Kept::Empty) => View::empty(),
            Err(failed) => return Err(Fault::Failed(failed.to_string())),
        };
        slot.view = Some(view.clone());
        Ok(view)
    }

    async fn view(&self, name: Name, caller: Path) -> Result<Answer, Fault> {
        let slot = self.slot(&name);
        let mut slot = slot.lock().await;
        let view = self.current(&name, &mut slot).await?;
        Ok(Answer::Value(seen(&caller, &view)?))
    }

    async fn watch(&self, name: Name, caller: Path) -> Result<Answer, Fault> {
        let slot = self.slot(&name);
        let mut slot = slot.lock().await;
        let view = self.current(&name, &mut slot).await?;
        let (tx, rx) = mpsc::channel(BEHIND);
        // The channel is empty, so the first view always fits.
        let _ = tx.try_send(Ok(seen(&caller, &view)?));
        slot.watchers.push((caller, tx));
        Ok(Answer::Stream(rx))
    }

    async fn change(&self, name: Name, caller: Path, change: Change) -> Result<Answer, Fault> {
        let slot = self.slot(&name);
        let mut slot = slot.lock().await;
        let old = self.current(&name, &mut slot).await?;
        let new = apply(&old, &caller, &change)
            .map_err(|refused| Fault::refused(refused.name(), refused.to_string()))?;
        let answer = seen(&caller, &new)?;
        if new != old {
            self.views
                .save(&name, &new)
                .await
                .map_err(|failed| Fault::Failed(failed.to_string()))?;
            slot.view = Some(new.clone());
            // A watcher that cannot take the view now has fallen behind, or gone.
            slot.watchers.retain(|(watcher, tx)| {
                seen(watcher, &new).is_ok_and(|item| tx.try_send(Ok(item)).is_ok())
            });
        }
        Ok(Answer::Value(answer))
    }
}

/// `view` as `caller` sees it, as a value.
fn seen(caller: &Path, view: &View) -> Result<Value, Fault> {
    serde_json::to_value(see(caller, view)).map_err(|e| Fault::Failed(e.to_string()))
}

/// The view's name; `describe` declares it a plain string.
fn name(text: &str) -> Result<Name, Fault> {
    Name::new(text).map_err(|e| Fault::bad_params(format!("name: {e}")))
}

impl<V: Views> Handler for Daemon<V> {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        match method {
            "view" => {
                let Named { name: text } = decode(params)?;
                self.view(name(&text)?, caller).await
            }
            "watch" => {
                let Named { name: text } = decode(params)?;
                self.watch(name(&text)?, caller).await
            }
            "open" => {
                let Targeted { name: text, tab } = decode(params)?;
                self.change(name(&text)?, caller, Change::Open(tab)).await
            }
            "close" => {
                let Targeted { name: text, tab } = decode(params)?;
                self.change(name(&text)?, caller, Change::Close(tab)).await
            }
            "arrange" => {
                let Arranged {
                    name: text,
                    tab,
                    arrangement,
                } = decode(params)?;
                self.change(name(&text)?, caller, Change::Arrange(tab, arrangement))
                    .await
            }
            other => Err(Fault::Malformed(Kind::Unknown, format!("no call {other}"))),
        }
    }
}
