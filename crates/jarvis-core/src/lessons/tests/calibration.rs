//! Synthetic calibration only. We prescribe the outcomes, so these scores cannot show
//! that a worker would read a warning or change its work in response.
use super::*;

const TRAIN: usize = 8;
const HOLDOUT: usize = 22;

// Zero-based positions of missing-test returns within one batch. Each other review approves.
struct Returns {
    without: &'static [usize],
    with: &'static [usize],
}

fn probability(rate: Rate) -> f64 {
    assert!(rate.tasks > 0);
    rate.repeated as f64 / rate.tasks as f64
}

fn squared_error(forecast: f64, observed: Rate) -> f64 {
    observed.repeated as f64 * (1.0 - forecast).powi(2)
        + (observed.tasks - observed.repeated) as f64 * forecast.powi(2)
}

fn held_out(before: Rate, after: Rate, labels: &[usize]) -> Rate {
    let observed = Rate { repeated: after.repeated - before.repeated, tasks: after.tasks - before.tasks };
    assert_eq!(observed, Rate { repeated: labels.len(), tasks: HOLDOUT });
    observed
}

fn compare(name: &str, train: Returns, later: Returns, expected_losses: (f64, f64), keep: bool) {
    let mut store = Store::open_in_memory().unwrap();
    let (team, dev) = project(&mut store);
    // Two distinct unwarned returns make the warning eligible. Interleave the other
    // training tasks. Skipping brief() is the no-advice path used by the supervisor.
    for seed in 0..2 {
        review(&store, &start(&store, &team).id, train.without.contains(&seed).then_some("missing test"));
    }
    for i in 0..TRAIN {
        if i >= 2 {
            review(&store, &start(&store, &team).id, train.without.contains(&i).then_some("missing test"));
        }
        let task = start(&store, &team);
        assert!(!brief(&store, &dev, &task).unwrap().is_empty());
        review(&store, &task.id, train.with.contains(&i).then_some("missing test"));
    }

    // Both forecasts use exactly the same history. Only one retains the exposure split.
    let fit = learned(&store, &team.id).unwrap().remove(0);
    assert_eq!(fit.id, "missing_test");
    assert_eq!(fit.without, Rate { repeated: train.without.len(), tasks: TRAIN });
    assert_eq!(fit.with, Rate { repeated: train.with.len(), tasks: TRAIN });
    assert!(fit.measured() && fit.active());
    let without = probability(fit.without);
    let with = probability(fit.with);
    let pooled = probability(Rate { repeated: fit.seen, tasks: fit.without.tasks + fit.with.tasks });

    // Every held-out task gets its assignment before ANY held-out review is recorded.
    let mut pending = Vec::new();
    for _ in 0..HOLDOUT {
        let control = start(&store, &team);
        let warned = start(&store, &team);
        assert!(!brief(&store, &dev, &warned).unwrap().is_empty());
        pending.push((control, warned));
    }
    let frozen = learned(&store, &team.id).unwrap().remove(0);
    assert_eq!((frozen.without, frozen.with), (fit.without, fit.with));
    for (i, (control, warned)) in pending.iter().enumerate() {
        review(&store, &control.id, later.without.contains(&i).then_some("missing test"));
        review(&store, &warned.id, later.with.contains(&i).then_some("missing test"));
    }

    let end = learned(&store, &team.id).unwrap().remove(0);
    let control = held_out(fit.without, end.without, later.without);
    let warned = held_out(fit.with, end.with, later.with);
    let n = control.tasks + warned.tasks;
    let split_loss = (squared_error(without, control) + squared_error(with, warned)) / n as f64;
    let pooled_loss = (squared_error(pooled, control) + squared_error(pooled, warned)) / n as f64;
    let next = start(&store, &team);
    let delivered = !brief(&store, &dev, &next).unwrap().is_empty();
    eprintln!("synthetic calibration {name} | train without {:?}, with {:?} | holdout without {control:?}, with {warned:?} \
        | Brier n={n} split={split_loss:.6} pooled={pooled_loss:.6} | next warning={delivered}", fit.without, fit.with);
    assert_eq!((split_loss, pooled_loss), expected_losses, "{name}");
    assert_eq!((end.active(), delivered), (keep, keep), "{name}");
}

#[test]
fn held_out_warning_rates_against_pooled_history() {
    const SIGNAL: Returns = Returns { without: &[0, 1, 3, 4, 6, 7], with: &[2, 6] };
    compare("persistent", SIGNAL, Returns {
        without: &[0, 1, 3, 4, 5, 7, 9, 10, 11, 12, 14, 17, 18, 21],
        with: &[1, 4, 6, 12, 16, 20],
    }, (9.75 / 44.0, 0.25), true);
    compare("equal", Returns { without: &[0, 1, 5], with: &[2, 3, 7] }, Returns {
        without: &[0, 3, 4, 6, 8, 10, 11, 12, 16, 19, 20],
        with: &[1, 2, 5, 7, 9, 11, 13, 14, 15, 17, 21],
    }, (0.265625, 0.265625), false);
    compare("reversed", SIGNAL, Returns {
        without: &[1, 5, 10, 13, 21],
        with: &[0, 1, 2, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14, 16, 17, 18, 20],
    }, (19.75 / 44.0, 0.25), false);
}
