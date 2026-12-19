//! Board counts have no release semantics. Count all tasks before filtering
//! the recent activity feed for a paired phone.
use jarvis_core::model::{Task, TaskStatus};

pub mod daily;

#[derive(serde::Serialize, Default)]
pub struct Progress {
    pub total: usize,
    pub done: usize,
    pub working: usize,
    pub planned: usize,
    pub review: usize,
    pub percent: Option<usize>,
}

pub fn progress(tasks: &[Task]) -> Progress {
    count(tasks.iter().map(|t| t.status))
}

fn count(statuses: impl Iterator<Item = TaskStatus>) -> Progress {
    let mut p = Progress::default();
    for status in statuses {
        p.total += 1;
        match status {
            TaskStatus::Done => p.done += 1,
            TaskStatus::Review => p.review += 1,
            TaskStatus::Todo => p.planned += 1,
            TaskStatus::InProgress => p.working += 1,
        }
    }
    if p.total > 0 {
        let rounded = (p.done * 100 + p.total / 2) / p.total;
        p.percent = Some(if p.done < p.total { rounded.min(99) } else { 100 });
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskStatus::*;
    #[test]
    fn empty_review_partial_and_complete_boards() {
        assert_eq!(count(std::iter::empty()).percent, None);
        let p = count([Done, Done, Done, Review, InProgress, InProgress, Todo, Todo].into_iter());
        assert_eq!((p.total, p.percent, p.review, p.working, p.planned), (8, Some(38), 1, 2, 2));
        assert_eq!(count([Done; 200].into_iter().chain([Review])).percent, Some(99));
        assert_eq!(count([Done].into_iter()).percent, Some(100));
    }
}
