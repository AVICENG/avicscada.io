//! Rust-owned equivalent of Niagara TLinkedListManager.
//! The Java intrusive element links are replaced with owned queue entries;
//! a value cannot be linked into two queues because enqueue transfers ownership.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkedQueueError {
    Poisoned,
}

#[derive(Debug)]
pub struct NiagaraLinkedQueue<T> {
    name: String,
    items: Mutex<VecDeque<T>>,
    ready: Condvar,
}

impl<T> NiagaraLinkedQueue<T> {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), items: Mutex::new(VecDeque::new()), ready: Condvar::new() }
    }

    pub fn name(&self) -> &str { &self.name }

    pub fn size(&self) -> Result<usize, LinkedQueueError> {
        self.items.lock().map(|items| items.len()).map_err(|_| LinkedQueueError::Poisoned)
    }

    pub fn is_empty(&self) -> Result<bool, LinkedQueueError> {
        self.items.lock().map(|items| items.is_empty()).map_err(|_| LinkedQueueError::Poisoned)
    }

    pub fn signal(&self) { self.ready.notify_all(); }

    pub fn add_to_head(&self, value: T) -> Result<(), LinkedQueueError> {
        self.items.lock().map_err(|_| LinkedQueueError::Poisoned)?.push_front(value);
        self.ready.notify_all();
        Ok(())
    }

    pub fn add_to_tail(&self, value: T) -> Result<(), LinkedQueueError> {
        self.items.lock().map_err(|_| LinkedQueueError::Poisoned)?.push_back(value);
        self.ready.notify_all();
        Ok(())
    }

    pub fn remove_from_head(&self) -> Result<Option<T>, LinkedQueueError> {
        Ok(self.items.lock().map_err(|_| LinkedQueueError::Poisoned)?.pop_front())
    }

    /// None waits indefinitely; Some(0) is a non-blocking poll.
    pub fn remove_from_head_wait(
        &self, timeout: Option<Duration>,
    ) -> Result<Option<T>, LinkedQueueError> {
        let mut items = self.items.lock().map_err(|_| LinkedQueueError::Poisoned)?;
        if items.is_empty() {
            match timeout {
                None => {
                    while items.is_empty() {
                        items = self.ready.wait(items).map_err(|_| LinkedQueueError::Poisoned)?;
                    }
                }
                Some(duration) if !duration.is_zero() => {
                    let (guard, _) = self.ready.wait_timeout_while(items, duration, |items| items.is_empty())
                        .map_err(|_| LinkedQueueError::Poisoned)?;
                    items = guard;
                }
                Some(_) => {}
            }
        }
        Ok(items.pop_front())
    }

    pub fn snapshot(&self) -> Result<Vec<T>, LinkedQueueError>
    where
        T: Clone,
    {
        self.items.lock().map(|items| items.iter().cloned().collect())
            .map_err(|_| LinkedQueueError::Poisoned)
    }
}
