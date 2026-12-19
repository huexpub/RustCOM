use super::*;
use std::collections::VecDeque;
use tokio::time::timeout;

fn connected() -> Access {
    let access = Access::new(Arc::new(Mutex::new(Log::new())), true);
    access.connect();
    access
}

fn drain(sub: &mut Subscription, limit: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let batch = sub.read(limit).unwrap();
        let progressed = !batch.events.is_empty();
        for event in batch.events {
            if event.dir == Direction::Rx {
                bytes.extend_from_slice(&event.bytes);
            }
        }
        if !progressed {
            return bytes;
        }
    }
}

#[test]
fn large_rx_fanout_reuses_one_delivery_for_independent_cursors() {
    let access = connected();
    let mut fast = access.subscribe();
    let mut medium = access.subscribe();
    let mut slow = access.subscribe();
    let mut expected = Vec::new();
    let mut fast_bytes = Vec::new();
    let mut medium_bytes = Vec::new();
    for seq in 0..4096u32 {
        let chunk: Vec<u8> = (0..128).map(|i| (seq as u8).wrapping_sub(i)).collect();
        expected.extend_from_slice(&chunk);
        access.receive(&chunk);
        if seq % 7 == 0 {
            for event in fast.read(64).unwrap().events {
                if event.dir == Direction::Rx {
                    fast_bytes.extend_from_slice(&event.bytes);
                }
            }
        }
        if seq % 257 == 0 {
            for event in medium.read(16).unwrap().events {
                if event.dir == Direction::Rx {
                    medium_bytes.extend_from_slice(&event.bytes);
                }
            }
        }
    }
    fast_bytes.extend(drain(&mut fast, 256));
    medium_bytes.extend(drain(&mut medium, 32));
    let slow_bytes = drain(&mut slow, 1024);
    assert_eq!(fast_bytes, expected);
    assert_eq!(medium_bytes, expected);
    assert_eq!(slow_bytes, expected);
    assert_eq!(fast_bytes.len(), 4096 * 128);
    assert_eq!(slow.read(1).unwrap().skipped, 0);
    assert_eq!(access.stats(), SessionStats::default());
}

#[test]
fn lagging_consumer_is_explicit_and_never_stalls_new_rx() {
    let access = connected();
    let mut lagging = access.subscribe();
    for seq in 0..9000u32 {
        access.receive(&[(seq % 95 + 32) as u8]);
    }
    let batch = lagging.read(32).unwrap();
    assert_eq!(batch.skipped, 9000 - LIMIT as u64);
    assert_eq!(batch.events.len(), 32);
    assert_eq!(batch.rx, 9000);
    assert!(access.stats().active_owner.is_none());
    // Reusing the newest cursor sees fresh data only, without duplicate delivery.
    let mut newest = access.subscribe();
    access.receive(b"tail");
    let batch = newest.read(8).unwrap();
    assert_eq!(batch.skipped, 0);
    assert_eq!(batch.events.len(), 1);
    assert_eq!(batch.events[0].text(), "tail");
}

#[tokio::test]
async fn mixed_manual_and_ticket_fifo_bounds_cancel_and_fairness() {
    let access = connected();
    let mut observer = access.subscribe();
    assert_eq!(access.stats(), SessionStats::default());
    let first = access.begin("active").unwrap();
    assert_eq!(access.stats().active_owner.as_deref(), Some("active"));

    for i in 0..MAX_MANUAL_QUEUE {
        access.enqueue(vec![i as u8]).unwrap();
    }
    assert!(access.enqueue(vec![0xff]).is_err());
    let mut tickets = VecDeque::new();
    for i in 0..MAX_TICKET_QUEUE {
        tickets.push_back((i, access.reserve(&format!("ticket-{i}")).unwrap()));
    }
    assert!(access.reserve("overflow").is_err());
    assert_eq!(access.stats().manual_pending, MAX_MANUAL_QUEUE);
    assert_eq!(access.stats().tickets_waiting, MAX_TICKET_QUEUE);

    // Queue expiry/cancellation must not consume a queue slot forever.
    let (_, cancelled) = tickets.remove(1).unwrap();
    assert!(
        timeout(Duration::from_millis(10), cancelled.acquire())
            .await
            .is_err()
    );
    first.finish();
    assert_eq!(access.stats().active_owner, None);

    // New manual writes accepted after tickets are reserved cannot overtake them.
    let limit = Duration::from_secs(1);
    for expected in 0..MAX_MANUAL_QUEUE as u8 {
        let job = timeout(limit, access.next_write()).await.unwrap();
        assert_eq!(job.bytes, [expected]);
        access.written(job);
        if expected == 0 {
            access.enqueue(vec![0xaa]).unwrap();
        }
    }
    assert!(
        timeout(Duration::from_millis(15), access.next_write())
            .await
            .is_err(),
        "late manual data must wait behind reserved tickets"
    );
    for (i, ticket) in tickets {
        let mut tx = timeout(limit, ticket.acquire()).await.unwrap().unwrap();
        let owner = format!("ticket-{i}");
        assert_eq!(access.stats().active_owner.as_deref(), Some(owner.as_str()));
        assert!(!access.stats().write_in_flight);
        let write = async {
            let job = timeout(limit, access.next_write()).await.unwrap();
            assert_eq!(job.bytes, [0x80, i as u8]);
            access.written(job);
        };
        let (result, ()) = tokio::join!(tx.exchange(vec![0x80, i as u8], vec![], limit), write);
        assert!(result.unwrap().is_empty());
        tx.finish();
    }
    assert_eq!(access.stats().tickets_waiting, 0);
    let job = timeout(limit, access.next_write()).await.unwrap();
    assert_eq!(job.bytes, [0xaa]);
    access.written(job);

    let tx_events: Vec<_> = observer
        .read(100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event.dir == Direction::Tx)
        .collect();
    let manual: Vec<u8> = tx_events
        .iter()
        .filter(|event| event.owner.is_none())
        .flat_map(|event| event.bytes.iter().copied())
        .collect();
    assert_eq!(manual.len(), MAX_MANUAL_QUEUE + 1);
    assert_eq!(
        manual[..MAX_MANUAL_QUEUE],
        (0..MAX_MANUAL_QUEUE as u8).collect::<Vec<_>>()
    );
    assert_eq!(manual[MAX_MANUAL_QUEUE], 0xaa);
    let owners: Vec<_> = tx_events
        .iter()
        .filter_map(|event| event.owner.as_deref())
        .collect();
    assert_eq!(owners.len(), MAX_TICKET_QUEUE - 1);
    assert!(!owners.contains(&"ticket-1"));
}

#[test]
fn stats_report_recovery_restore_and_revocation() {
    let access = connected();
    let tx = access.begin("diagnostic").unwrap();
    access.enqueue(vec![1]).unwrap();
    let ticket = access.reserve("waiter").unwrap();
    let stats = access.stats();
    assert_eq!(stats.active_owner.as_deref(), Some("diagnostic"));
    assert_eq!(stats.manual_pending, 1);
    assert_eq!(stats.tickets_waiting, 1);
    assert!(!stats.write_in_flight && !stats.revoked && !stats.restoring);
    drop(ticket);
    drop(tx);
    let recovering = access.stats();
    assert!(recovering.manual_pending == 1);
    assert_eq!(recovering.tickets_waiting, 0);
    assert!(recovering.active_owner.is_none());
    assert!(recovering.recovering_ms.is_some());
    access.receive(b"tail");
    access.revoke();
    let revoked = access.stats();
    assert!(revoked.revoked);
    assert_eq!(revoked.manual_pending, 0);
    assert_eq!(revoked.recovering_ms, None);
}
