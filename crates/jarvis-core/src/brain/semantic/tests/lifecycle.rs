//! Run in isolation with --ignored --nocapture and the pinned model folder.
use super::*;

#[test]
#[ignore = "requires pinned local model files and waits for the real two-minute idle timeout"]
fn measure_worker_through_idle_and_restart() {
    let _worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    let folder = PathBuf::from(std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline model folder"));
    let profile = tempfile::tempdir().unwrap();
    let compare = |phase: &str, opening| {
        let questions = (0..MAX_QUESTIONS)
            .map(|n| format!("När går dagens sista tåg till station nummer {n}?"))
            .collect();
        let mut request = Request::new(profile.path(), "When is the last train to station 17?", questions);
        request.opening = opening;
        let started = Instant::now();
        let reply = run(&folder, request);
        println!("EMBED_WORKER phase={phase} questions={MAX_QUESTIONS} elapsed_us={}", started.elapsed().as_micros());
        let scores = reply.expect("comparison must finish within the caller deadline");
        assert_eq!(scores.len(), MAX_QUESTIONS);
        assert!(scores.iter().all(|score| score.is_some_and(f32::is_finite)));
        scores
    };

    println!("EMBED_WORKER pid={} phase=before", std::process::id());
    // Only the opt-in measurement gives an external sampler time to see the baseline and idle state.
    let sample_window = Duration::from_secs(2);
    std::thread::sleep(sample_window);
    let (opening, worker) = mpsc::channel();
    let cold = compare("cold", Some(opening));
    assert_eq!(worker.try_recv(), Ok(()), "run this test in a fresh process");
    let warm = compare("warm", None);
    let last_reply = Instant::now();
    assert_eq!(warm, cold);
    assert_eq!(
        worker.recv_timeout(IDLE + Duration::from_secs(10)),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "the model was not released after idle"
    );
    let idle = last_reply.elapsed();
    println!("EMBED_WORKER phase=idle elapsed_ms={}", idle.as_millis());
    assert!(idle + Duration::from_secs(1) >= IDLE, "worker stopped before idle");

    std::thread::sleep(sample_window);
    let (opening, restarted) = mpsc::channel();
    let again = compare("restart", Some(opening));
    assert_eq!(restarted.try_recv(), Ok(()));
    assert_eq!(again, cold);
}
