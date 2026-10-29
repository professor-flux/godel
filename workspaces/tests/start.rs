//! One process per path.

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
            tokio::spawn(async move { ws.start(&user(), &path, sh("exec sleep 1000"), None).await })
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
}
