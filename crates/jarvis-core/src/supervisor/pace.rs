//! Tells Anton's log which step of slow work took the time. Everybody waits for a slow pass.
use std::cell::RefCell;
use std::time::{Duration, Instant};

const SLOW: Duration = Duration::from_secs(1);

thread_local! {
    static STEPS: RefCell<Option<(Instant, Vec<(&'static str, Duration)>)>> = const { RefCell::new(None) };
}

/// Runs the work and logs it if it was slow.
pub(super) fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let begun = Instant::now();
    STEPS.set(Some((begun, Vec::new())));
    let done = work();
    if let Some((_, steps)) = STEPS.take() {
        if begun.elapsed() >= SLOW { eprintln!("Slow {what}: {}", told(begun.elapsed(), steps)); }
    }
    done
}

/// A step ends here. Nothing happens in work that is not timed.
pub(super) fn step(name: &'static str) {
    STEPS.with_borrow_mut(|now| if let Some((last, steps)) = now {
        let took = last.elapsed();
        *last = Instant::now();
        match steps.iter_mut().find(|(n, _)| *n == name) {
            Some((_, all)) => *all += took,
            None => steps.push((name, took)),
        }
    });
}

/// The whole time and the steps that matter, the slowest first.
fn told(all: Duration, mut steps: Vec<(&'static str, Duration)>) -> String {
    steps.retain(|(_, took)| *took * 20 >= all);
    steps.sort_by_key(|(_, took)| std::cmp::Reverse(*took));
    let steps: String = steps.iter().map(|(name, took)| format!(", {name} {} ms", took.as_millis())).collect();
    format!("{} ms{steps}", all.as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_pass_names_its_slowest_step_first() {
        let ms = Duration::from_millis;
        assert_eq!(told(ms(2000), vec![("tasks", ms(300)), ("night", ms(4)), ("turns", ms(1690))]), "2000 ms, turns 1690 ms, tasks 300 ms");
        step("not timed");
        timed("pass", || { step("a"); step("b"); step("a"); STEPS.with_borrow(|now| assert_eq!(now.as_ref().unwrap().1.len(), 2)) });
        assert!(STEPS.with_borrow(Option::is_none));
    }
}
