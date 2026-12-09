//! `StatsCell`: the latest `/api/stats` body, built once per tick and shared with the HTTP
//! workers as an `Arc<str>`.

use std::sync::{Arc, Mutex, PoisonError};

use crate::model::{INITIAL_JSON, Stats};

/// Shared holder of the latest JSON body; cloning it shares the same value.
#[derive(Debug, Clone)]
pub struct StatsCell {
    inner: Arc<Mutex<Arc<str>>>,
}

impl StatsCell {
    /// Creates a cell holding exactly `{"ready":false}`.
    pub fn new() -> Self {
        let initial: Arc<str> = Arc::from(INITIAL_JSON);
        Self {
            inner: Arc::new(Mutex::new(initial)),
        }
    }

    /// Returns the latest body.
    pub fn get(&self) -> Arc<str> {
        let guard = self.inner.lock();
        let slot = guard.unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&slot)
    }

    /// Replaces the body with ready-made JSON text.
    pub fn set_json(&self, json: &str) {
        let guard = self.inner.lock();
        let mut slot = guard.unwrap_or_else(PoisonError::into_inner);
        *slot = Arc::from(json);
    }

    /// Serializes `stats` and makes it the latest body.
    pub fn publish(&self, stats: &Stats) -> Result<(), serde_json::Error> {
        let json = serde_json::to_string(stats)?;
        self.set_json(&json);
        Ok(())
    }
}

impl Default for StatsCell {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_the_initial_value() {
        let cell = StatsCell::new();
        assert_eq!(&*cell.get(), "{\"ready\":false}");
    }

    #[test]
    fn clones_share_the_latest_value() {
        let cell = StatsCell::new();
        let other = cell.clone();
        cell.set_json("{}");
        assert_eq!(&*other.get(), "{}");
    }
}
