use super::*;
use tokio::time::timeout;

const SHORT: Duration = Duration::from_millis(50);
const LONG: Duration = Duration::from_secs(5);

fn is_in_doubt(requests: &Requests) -> bool {
    requests.0.borrow().is_in_doubt
}

#[tokio::test]
async fn asking_again_never_waits_for_whoever_waits() {
    let requests = Requests::default();
    let first = requests.send().unwrap();
    let mut waiting = std::pin::pin!(requests.wait(LONG, have_arrived));
    assert!(timeout(SHORT, &mut waiting).await.is_err());
    // Nobody looks after the one that waits while this goes on.
    let second = requests.send().unwrap();
    drop(first);
    assert!(timeout(SHORT, &mut waiting).await.is_err());
    drop(second);
    timeout(LONG, waiting).await.unwrap();
    assert!(!is_in_doubt(&requests));
}

#[tokio::test]
async fn nothing_is_sent_while_it_is_quiet() {
    let requests = Requests::default();
    let quiet = requests.hold(|_| ());
    assert!(requests.send().is_none());
    assert!(requests.0.borrow().was_held && !quiet.after_any());
    // The timer of an open read may want it at the same time as the session.
    let other = requests.hold(|_| ());
    drop(quiet);
    assert!(requests.send().is_none());
    // Also if whoever wanted it is dropped halfway.
    drop(other);
    assert!(requests.send().is_some());
}

#[tokio::test]
async fn a_request_that_is_lost_does_not_block_but_leaves_a_doubt() {
    let requests = Requests::default();
    drop(requests.send().unwrap());
    assert!(!is_in_doubt(&requests), "it was never handed over");

    let handed_over = requests.send().unwrap();
    let dropped = tokio::spawn(async move {
        let handed_over = handed_over;
        handed_over.may_arrive.store(true, Ordering::SeqCst);
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;
    dropped.abort();
    timeout(LONG, requests.wait(LONG, have_arrived))
        .await
        .unwrap();
    assert!(is_in_doubt(&requests));
}

#[tokio::test]
async fn no_wait_lasts_for_ever() {
    let requests = Requests::default();
    let _forgotten = requests.send().unwrap();
    timeout(LONG, requests.wait(SHORT, have_arrived))
        .await
        .unwrap();
    assert!(is_in_doubt(&requests));
}
