use super::*;

mod lifecycle;

// run() has one process-wide worker. Keep the tests that change its folder apart.
static WORKER: Mutex<()> = Mutex::new(());

// Only the first request opens the encoder. Keep a sender until the worker exits.
pub(super) fn observe_open(request: &Request) -> Option<mpsc::Sender<()>> {
    let opening = request.opening.as_ref()?;
    opening.send(()).expect("worker observer stopped before setup");
    Some(opening.clone())
}

#[test]
fn replacing_a_question_evicts_its_old_vector_and_never_uses_another_profile() {
    let mut cache = Cache::default();
    let mut calls = Vec::new();
    let mut encode = |s: &str| {
        calls.push(s.to_owned());
        Ok([1.0; 384])
    };
    cache.for_questions(Path::new("one"), &["A".into(),"B".into()], &mut encode).unwrap();
    cache.for_questions(Path::new("one"), &["C".into(),"B".into()], &mut encode).unwrap();
    assert_eq!(cache.vectors.len(), 2);
    cache.for_questions(Path::new("one"), &["A".into(),"B".into()], &mut encode).unwrap();
    cache.for_questions(Path::new("two"), &["A".into(),"B".into()], &mut encode).unwrap();
    assert_eq!(calls, ["A","B","C","A","A","B"]);
}

#[test]
fn only_an_oversized_document_can_be_skipped_without_a_score() {
    let mut cache = Cache::default();
    let docs = ["fits".into(), "oversized".into(), "also fits".into()];
    let encoded = cache.for_questions(Path::new("one"), &docs, |s| match s {
        "oversized" => Err(encoder::OutsideWindow.into()),
        _ => Ok([1.0; 384]),
    }).unwrap();
    assert_eq!(encoded.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, true]);
    assert_eq!(cache.vectors.len(), 2);
    let error = cache.for_questions(Path::new("two"), &docs, |_| anyhow::bail!("inference failed"));
    assert!(error.is_err());
}

#[test]
fn a_busy_or_slow_encoder_cannot_hold_up_the_chat_indefinitely() {
    let (send, receive) = mpsc::sync_channel(1);
    let at = Instant::now();
    assert!(matches!(wait(receive, Duration::ZERO), Err(Failure::Timeout)));
    assert!(at.elapsed() < Duration::from_secs(1));
    assert!(send.send(Ok(vec![Some(0.95)])).is_err());
    let (send, receive) = mpsc::sync_channel(1);
    drop(send);
    assert!(matches!(wait(receive, Duration::from_secs(1)), Err(Failure::Stopped)));
}

#[test]
fn a_late_reply_drops_the_score_without_reencoding_the_same_permitted_history() {
    let make = |profile: &str, question: &str, previous: &[&str]| {
        let (reply, receive) = mpsc::sync_channel(1);
        let questions = previous.iter().map(|text| (*text).to_owned()).collect();
        let request = Request::new(Path::new(profile), question, questions);
        (Job { request, reply }, receive)
    };
    let (late, timed_out) = make("one", "late?", &["kept", "forgotten"]);
    assert_eq!(wait(timed_out, Duration::ZERO), Err(Failure::Timeout));
    let (send, input) = mpsc::sync_channel(3);
    let (next, answer) = make("one", "next?", &["kept", "new"]);
    let (again, restored) = make("one", "again?", &["forgotten"]);
    let (other, isolated) = make("two", "other?", &["forgotten"]);
    for job in [next, again, other] { assert!(send.send(job).is_ok()); }
    drop(send);

    let mut encoded = Vec::new();
    serve(late, input, |text| {
        encoded.push(text.to_owned());
        let mut vector = [0.0; 384];
        vector[usize::from(matches!(text, "next?" | "new"))] = 1.0;
        Ok(vector)
    });
    assert_eq!(answer.recv().unwrap().unwrap(), [Some(0.0), Some(1.0)]);
    for current in [restored, isolated] {
        assert_eq!(current.recv().unwrap().unwrap(), [Some(1.0)]);
    }
    assert_eq!(encoded, [
        "late?", "kept", "forgotten",
        "next?", "new",
        "again?", "forgotten",
        "other?", "forgotten",
    ]);
}

#[test]
fn failed_inference_cannot_leave_partly_computed_history_for_the_next_request() {
    let profile = Path::new("one");
    let (reply, failed) = mpsc::sync_channel(1);
    let request = Request::new(profile, "late?", vec!["kept".into(), "broken".into()]);
    let first = Job { request, reply };
    let (send, input) = mpsc::sync_channel(1);
    let (reply, next) = mpsc::sync_channel(1);
    let request = Request::new(profile, "again?", vec!["kept".into()]);
    assert!(send.send(Job { request, reply }).is_ok());
    drop(send);
    let mut encoded = Vec::new();
    serve(first, input, |text| {
        encoded.push(text.to_owned());
        if text == "broken" { anyhow::bail!("inference failed") }
        Ok([0.0; 384])
    });
    assert_eq!(failed.recv().unwrap(), Err(Failure::Invalid));
    assert_eq!(next.recv().unwrap().unwrap(), [Some(0.0)]);
    assert_eq!(encoded, ["late?", "kept", "broken", "again?", "kept"]);
}

#[test]
fn a_missing_or_incomplete_model_is_optional() {
    let _worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let broken = tempfile::tempdir().unwrap();
    let request = || Request::new(dir.path(), "A question?", vec!["A past question?".to_owned()]);
    assert!(matches!(run(dir.path(), request()), Err(Failure::Unavailable)));
    std::fs::write(broken.path().join("onnxruntime.dll"), b"not a runtime").unwrap();
    assert!(matches!(run(broken.path(), request()), Err(Failure::Unavailable)));
}

#[test]
fn failed_model_setup_is_not_repeated_for_every_turn() {
    let _worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let (opening, attempts) = mpsc::channel();
    for folder in [first.path(), second.path()] {
        for _ in 0..3 {
            let mut request = Request::new(folder, "A question?", vec!["A past question?".to_owned()]);
            request.opening = Some(opening.clone());
            assert_eq!(run(folder, request), Err(Failure::Unavailable));
        }
        assert_eq!(attempts.try_iter().count(), 1, "expected one setup attempt per folder");
    }
}

#[test]
fn expired_setup_delay_disconnects_the_worker_for_a_fresh_attempt() {
    let (sender, input) = mpsc::sync_channel(1);
    let (reply, received) = mpsc::sync_channel(1);
    let request = || Request::new(Path::new("one"), "A question?", vec!["A past question?".to_owned()]);
    let job = Job { request: request(), reply: reply.clone() };
    unavailable(job, input, Instant::now());
    assert_eq!(received.try_recv(), Ok(Err(Failure::Unavailable)));
    let next = Job { request: request(), reply };
    assert!(matches!(sender.try_send(next), Err(mpsc::TrySendError::Disconnected(_))));
}
