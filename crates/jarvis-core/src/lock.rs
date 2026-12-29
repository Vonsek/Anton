//! A mutex that stays usable after a crash in one job. The standard one refuses every later
//! lock, so one failed step would stop all work until the program is restarted.
use std::convert::Infallible;
use std::sync::{MutexGuard, PoisonError, TryLockError};

#[derive(Debug, Default)]
pub struct Mutex<T>(std::sync::Mutex<T>);

impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    /// Never fails. The result keeps the usual `lock().unwrap()` form.
    pub fn lock(&self) -> Result<MutexGuard<'_, T>, Infallible> {
        Ok(self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn try_lock(&self) -> Result<MutexGuard<'_, T>, TryLockError<MutexGuard<'_, T>>> {
        match self.0.try_lock() {
            Err(TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Mutex;

    #[test]
    fn a_crash_while_holding_the_lock_does_not_close_it() {
        let shared = Mutex::new(1);
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut value = shared.lock().unwrap();
            *value = 2;
            panic!("fixture");
        }));
        assert!(crash.is_err());
        assert_eq!(*shared.lock().unwrap(), 2);
        assert!(shared.try_lock().is_ok());
    }
}
