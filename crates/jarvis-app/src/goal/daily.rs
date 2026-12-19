//! Count the whole local day, retaining only the newest rows the sidebar can show.
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use jarvis_core::model::TaskStatus;
use std::ops::Range;

const LIMIT: usize = 8;

pub struct Completions<T> {
    pub count: usize,
    pub latest: Vec<T>,
}

fn midnight(day: NaiveDate) -> Option<i64> {
    let local = Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?);
    Some(local.earliest()?.timestamp_millis())
}

pub fn for_day<T>(
    day: NaiveDate,
    items: impl Iterator<Item = (T, TaskStatus, i64)>,
) -> Completions<T> {
    // Use consecutive local midnights. A clock change can shorten or extend a day.
    let range = midnight(day)
        .zip(day.succ_opt().and_then(midnight))
        .map(|(start, end)| start..end);
    collect(items, |ms| belongs_to_day(ms, day, range.as_ref()))
}

fn belongs_to_day(ms: i64, day: NaiveDate, range: Option<&Range<i64>>) -> bool {
    if let Some(range) = range {
        return range.contains(&ms);
    }
    // Some zones skip local midnight. Keep those dates accurate too.
    DateTime::from_timestamp_millis(ms)
        .is_some_and(|time| time.with_timezone(&Local).date_naive() == day)
}

fn collect<T>(
    items: impl Iterator<Item = (T, TaskStatus, i64)>,
    includes: impl Fn(i64) -> bool,
) -> Completions<T> {
    let mut count = 0;
    let mut rows: Vec<(i64, T)> = Vec::with_capacity(LIMIT);
    for (item, status, ms) in items {
        if status != TaskStatus::Done || !includes(ms) {
            continue;
        }
        count += 1;
        // Keep equal timestamps in the same order as the board.
        let index = rows.partition_point(|(when, _)| *when >= ms);
        if index < LIMIT {
            if rows.len() == LIMIT {
                rows.pop();
            }
            rows.insert(index, (ms, item));
        }
    }
    Completions {
        count,
        latest: rows.into_iter().map(|(_, row)| row).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskStatus::*;

    #[test]
    fn only_done_inside_the_local_calendar_day() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let start = midnight(day).unwrap();
        let end = midnight(day.succ_opt().unwrap()).unwrap();
        let entries = [
            (0, Done, start - 1),
            (1, Done, start),
            (2, Review, start + 10),
            (3, InProgress, end - 2),
            (4, Done, end - 1),
            (5, Done, end),
        ];
        let result = for_day(day, entries.into_iter());
        assert_eq!(result.count, 2);
        assert_eq!(result.latest, [4, 1]);
        for (_, _, ms) in entries {
            assert_eq!(belongs_to_day(ms, day, None), (start..end).contains(&ms));
        }
        assert!(!belongs_to_day(i64::MAX, day, None));
    }

    #[test]
    fn all_matches_count_even_when_only_eight_rows_are_drawn() {
        let items = (0..10_000).map(|id| (id, Done, id / 2));
        let result = collect(items, |_| true);
        assert_eq!(result.count, 10_000);
        assert_eq!(
            result.latest,
            [9998, 9999, 9996, 9997, 9994, 9995, 9992, 9993]
        );
    }
}
