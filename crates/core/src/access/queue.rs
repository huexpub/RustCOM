//! A ticket is allocated on the caller thread, before spawning a plugin worker.
//! Manual sends already accepted go first. Later sends cannot starve the ticket.
use super::*;

pub(super) struct Waiter {
    pub(super) signal: Arc<Notify>,
    pub(super) manual_before: usize,
}

impl Schedule {
    pub(crate) fn cancel_manual(&mut self) {
        self.manual.clear();
        for w in &mut self.waiters {
            w.manual_before = 0;
        }
        self.signal_front();
    }
    pub(super) fn signal_front(&self) {
        if let Some(front) = self.waiters.front() {
            front.signal.notify_one();
        }
    }

    pub(super) fn take_manual(&mut self) -> Option<Vec<u8>> {
        if self.waiters.front().is_some_and(|w| w.manual_before == 0) {
            return None;
        }
        let bytes = self.manual.pop_front()?;
        for w in &mut self.waiters {
            w.manual_before -= 1;
        }
        Some(bytes)
    }
}

/// A bounded, cancellation-safe position in this connection's FIFO.
pub struct Ticket {
    access: Access,
    owner: String,
    signal: Arc<Notify>,
}

impl Access {
    pub fn reserve(&self, owner: &str) -> Result<Ticket, String> {
        if owner.trim().is_empty() {
            return Err("事务来源不能为空".into());
        }
        let mut log = self.log.lock().unwrap();
        if !log.connected() {
            return Err(INVALID.into());
        }
        let s = &mut log.schedule;
        if s.waiters.len() >= MAX_TICKET_QUEUE {
            return Err("串口事务队列已满".into());
        }
        let signal = Arc::new(Notify::new());
        s.waiters.push_back(Waiter {
            signal: signal.clone(),
            manual_before: s.manual.len(),
        });
        Ok(Ticket {
            access: self.clone(),
            owner: owner.into(),
            signal,
        })
    }
}

impl Ticket {
    pub async fn acquire(self) -> Result<Transaction, String> {
        loop {
            let recovery = {
                let mut log = self.access.log.lock().unwrap();
                if !log.connected() {
                    return Err(INVALID.into());
                }
                let s = &mut log.schedule;
                if s.waiters
                    .front()
                    .is_some_and(|w| Arc::ptr_eq(&w.signal, &self.signal) && w.manual_before == 0)
                    && !s.writing
                    && s.active.is_none()
                {
                    if s.recovering().is_none() {
                        s.waiters.pop_front();
                        return self.access.start_transaction(&mut log, &self.owner);
                    }
                    s.recovering()
                } else {
                    None
                }
            };
            if let Some(deadline) = recovery {
                let _ = tokio::time::timeout_at(deadline.into(), self.signal.notified()).await;
            } else {
                self.signal.notified().await;
            }
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut log = self.access.log.lock().unwrap();
        let s = &mut log.schedule;
        if let Some(i) = s
            .waiters
            .iter()
            .position(|w| Arc::ptr_eq(&w.signal, &self.signal))
        {
            s.waiters.remove(i);
            s.signal_front();
            self.access.wake.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connected() -> Access {
        let access = Access::new(Arc::new(Mutex::new(Log::new())), true);
        access.connect();
        access
    }
    #[tokio::test]
    async fn manual_and_plugin_fifo_is_per_generation() {
        let a = connected();
        let active = a.begin("current").unwrap();
        a.enqueue(vec![1]).unwrap();
        let first = a.reserve("first").unwrap();
        let cancelled = a.reserve("cancelled").unwrap();
        a.enqueue(vec![2]).unwrap();
        let second = a.reserve("second").unwrap();
        a.enqueue(vec![3]).unwrap();
        drop(cancelled);
        let limit = Duration::from_secs(1);
        active.finish();
        for (index, ticket) in [first, second].into_iter().enumerate() {
            let job = tokio::time::timeout(limit, a.next_write()).await.unwrap();
            assert_eq!(job.bytes, [index as u8 + 1]);
            a.written(job);
            assert!(a.begin("overtake").is_err());
            let t = tokio::time::timeout(limit, ticket.acquire())
                .await
                .unwrap()
                .unwrap();
            t.finish();
        }
        let job = tokio::time::timeout(limit, a.next_write()).await.unwrap();
        assert_eq!(job.bytes, [3]);
        a.written(job);
        let stale = a.reserve("stale").unwrap();
        a.revoke();
        assert!(stale.acquire().await.is_err());
        assert!(a.reserve("revoked").is_err());
    }
    #[tokio::test]
    async fn cancellation_unblocks_waiters_without_replaying_manual_data() {
        let a = connected();
        let t = a.begin("current").unwrap();
        a.enqueue(vec![1]).unwrap();
        let first = a.reserve("cancel").unwrap();
        let second = a.reserve("next").unwrap();
        a.log.lock().unwrap().schedule.cancel_manual();
        t.finish();
        let mut future = Box::pin(second.acquire());
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut future)
                .await
                .is_err()
        );
        drop(first);
        tokio::time::timeout(Duration::from_secs(1), future)
            .await
            .unwrap()
            .unwrap()
            .finish();
        assert!(a.begin("free").is_ok());
    }
}
