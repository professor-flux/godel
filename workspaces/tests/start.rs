//! One process per path, whether starts or runs race for it.

mod support;

use support::*;
use workspaces::{Error, Refused, Status};

#[tokio::test]
async fn concurrent_starts_give_one() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/one");
    let starts: Vec<_> = (0..16)
        .map(|_| {
            let ws = ws.clone();
            let path = path.clone();
            tokio::spawn(async move { ws.start(&user(), &path, sh(HELD), None).await })
        })
        .collect();
    let mut started = 0;
    for start in starts {
        match start.await.unwrap() {
            Ok(process) => {
                assert_eq!(process.status, Status::Running);
                started += 1;
            }
            Err(Error::Refused(Refused::Exists)) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(started, 1);
    assert_eq!(fx.scopes(), 1);

    // Runs of a saved process race as starts do.
    let view = View::attach(&ws, &user(), &path).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let holder = number(&view.contents(), "holder=");
    let mut watch = Watch::open(&ws, &user(), &path).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;
    let runs: Vec<_> = (0..16)
        .map(|_| {
            let ws = ws.clone();
            let path = path.clone();
            tokio::spawn(async move { ws.run(&user(), &path, None).await })
        })
        .collect();
    let mut ran = 0;
    for run in runs {
        match run.await.unwrap() {
            Ok(process) => {
                assert_eq!(process.status, Status::Running);
                ran += 1;
            }
            Err(Error::Refused(Refused::Exists)) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(ran, 1);
    assert_eq!(fx.scopes(), 1);
}
