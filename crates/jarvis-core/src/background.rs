//! Short background jobs that reuse finished threads.
//!
//! With the desktop's graphics driver loaded, every new thread leaves about 90 KB behind in the
//! process. Jobs that run every few seconds must therefore not start a thread each time.
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

type Job = Box<dyn FnOnce() + Send>;

/// Idle threads kept for the next job. More than this at once still run, then end.
const KEEP: usize = 8;
static IDLE: Mutex<Vec<Sender<Job>>> = Mutex::new(Vec::new());

fn idle() -> std::sync::MutexGuard<'static, Vec<Sender<Job>>> {
    IDLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the job at once, on an idle thread when there is one. It never waits behind another job.
pub fn run(job: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let mut job: Job = Box::new(job);
    loop {
        let Some(worker) = idle().pop() else { break };
        match worker.send(job) {
            Ok(()) => return Ok(()),
            Err(returned) => job = returned.0,
        }
    }
    std::thread::Builder::new().name("anton-worker".into()).spawn(move || {
        let mut job = job;
        loop {
            // The panic hook has already reported it. The thread itself is still sound.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            let (send, next) = channel();
            {
                let mut idle = idle();
                if idle.len() >= KEEP {
                    return;
                }
                idle.push(send);
            }
            match next.recv() {
                Ok(following) => job = following,
                Err(_) => return,
            }
        }
    }).map(drop)
}

/// Runs a step of a job and gives a panic back as an error, for jobs that must tell how they ended.
pub(crate) fn caught<T>(step: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)).unwrap_or_else(|crash| {
        let text = crash.downcast_ref::<String>().map(String::as_str)
            .or_else(|| crash.downcast_ref::<&str>().copied()).unwrap_or("okänt fel");
        Err(anyhow::anyhow!("Internt fel: {text}"))
    })
}

/// Like `run`, with the result sent back. A panic closes the channel without a result.
pub fn result<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> std::io::Result<Receiver<T>> {
    let (send, receive) = channel();
    run(move || {
        let _ = send.send(job());
    })?;
    Ok(receive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::Duration;

    #[test]
    fn repeated_jobs_share_threads_and_survive_a_panic() {
        let wait = Duration::from_secs(10);
        let mut threads = HashSet::new();
        for n in 0..200 {
            if n == 50 {
                assert!(result(|| panic!("expected in this test")).unwrap().recv_timeout(wait).is_err());
            }
            threads.insert(result(|| std::thread::current().id()).unwrap().recv_timeout(wait).unwrap());
        }
        // Other tests share the pool, so leave room for theirs.
        assert!(threads.len() < 50, "{} threads for 200 jobs", threads.len());
    }

    #[test]
    fn a_blocked_job_never_delays_the_next_one() {
        let (release, blocked) = channel::<()>();
        let blocked = std::sync::Arc::new(Mutex::new(blocked));
        let held: Vec<_> = (0..KEEP * 2).map(|_| {
            let blocked = blocked.clone();
            result(move || { let _ = blocked.lock().unwrap().recv(); }).unwrap()
        }).collect();
        assert_eq!(result(|| 7).unwrap().recv_timeout(Duration::from_secs(10)), Ok(7));
        drop(release);
        for job in held {
            job.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    }
}
