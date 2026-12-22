use super::*;
#[test]
fn utf8_across_interleaved_reads() {
    let mut log = Log::new();
    for b in "串口🦀".bytes() {
        log.push(Direction::Rx, &[b]);
        log.push(Direction::Tx, b"X");
    }
    let text: String = log
        .events
        .iter()
        .filter(|e| e.dir == Direction::Rx)
        .map(Event::text)
        .collect();
    assert_eq!(text, "串口🦀");
    log.push(Direction::Rx, &[255, 0, 65]);
    assert_eq!(log.events.back().unwrap().text(), "�\0A");
}
#[test]
fn config_char_time_matches_line_settings() {
    let config = Config {
        baud: 9600,
        bits: DataBits::Eight,
        parity: Parity::None,
        stop: StopBits::One,
        ..Default::default()
    };
    assert_eq!(config.char_bits(), 10);
    assert_eq!(config.char_us(), 1042);
    let config = Config {
        baud: 115200,
        bits: DataBits::Eight,
        parity: Parity::Even,
        stop: StopBits::Two,
        ..Default::default()
    };
    assert_eq!(config.char_bits(), 12);
    assert_eq!(config.char_us(), 105);
    assert_eq!(line_char_us(0, 9600), 0);
    assert_eq!(line_char_us(10, 0), 0);
}

#[test]
fn live_events_capture_char_time_and_transaction_baud() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let config = Config {
        port: DEMO.into(),
        baud: 9600,
        ..Default::default()
    };
    let session = Session::open(config).unwrap();
    wait(&session, |b| b.status == Status::Connected);
    session.write(b"abcd".to_vec()).unwrap();
    let batch = wait(&session, |b| b.rx >= 4);
    let rx = batch.events.iter().find(|e| e.dir == Direction::Rx).unwrap();
    assert_eq!(rx.char_us(), 1042);

    let mut transaction = session.access().begin("test").unwrap();
    transaction.set_baud_rate(19200).unwrap();
    let reply = rt
        .block_on(transaction.exchange(
            b"xy".to_vec(),
            b"xy".to_vec(),
            Duration::from_secs(1),
        ))
        .unwrap();
    assert_eq!(reply, b"xy");
    let batch = wait(&session, |b| b.rx >= 6);
    let rx = batch.events.iter().rev().find(|e| e.dir == Direction::Rx).unwrap();
    assert_eq!(rx.char_us(), 521);
    transaction.finish();

    session.write(b"z".to_vec()).unwrap();
    let batch = wait(&session, |b| b.rx >= 7);
    let rx = batch.events.iter().rev().find(|e| e.dir == Direction::Rx).unwrap();
    assert_eq!(rx.char_us(), 1042);
}

#[test]
fn burst_preserves_byte_order() {
    let s = Session::open(Config::default()).unwrap();
    wait(&s, |b| b.status == Status::Connected);
    assert!(s.write(vec![0; MAX_SEND + 1]).is_err());
    let mut expected = Vec::new();
    for i in 0..32 {
        let chunk = vec![i; MAX_SEND];
        expected.extend_from_slice(&chunk);
        s.write(chunk).unwrap();
    }
    let b = wait(&s, |b| b.rx == expected.len() as u64);
    let received: Vec<u8> = b
        .events
        .iter()
        .filter(|e| e.dir == Direction::Rx)
        .flat_map(|e| e.bytes.iter().copied())
        .collect();
    assert_eq!(expected, received);
}
#[test]
fn binary_encoding() {
    assert_eq!(encode("00 ff41", true, "").unwrap(), [0, 255, 65]);
    assert!(encode("0", true, "").is_err());
    assert!(encode("GG", true, "").is_err());
    assert_eq!(encode("中", false, "\r\n").unwrap(), "中\r\n".as_bytes());
}
#[test]
fn lag_is_explicit() {
    let mut l = Log::new();
    for _ in 0..LIMIT + 7 {
        l.push(Direction::Rx, b"x")
    }
    let b = l.since(0);
    assert_eq!(b.skipped, 7);
    assert_eq!(b.events.len(), LIMIT);
    assert!(l.since(b.next).events.is_empty());
    assert_eq!(b.rx, LIMIT as u64 + 7);
}
fn wait(s: &Session, test: impl Fn(&Batch) -> bool) -> Batch {
    let now = Instant::now();
    loop {
        let b = s.read(0);
        if test(&b) {
            return b;
        }
        assert!(now.elapsed() < Duration::from_secs(3), "{:?}", b.status);
        std::thread::sleep(Duration::from_millis(5))
    }
}
#[test]
fn control_lines_demo_and_hardware_flow() {
    let mut s = Session::open(Config::default()).unwrap();
    assert!(s.set_control(ControlLine::Dtr, true).is_err());
    wait(&s, |b| b.status == Status::Connected);
    assert_eq!(
        s.control(),
        ControlLines {
            dtr: false,
            rts: false
        }
    );
    assert_eq!(
        s.set_control(ControlLine::Dtr, true).unwrap(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    assert_eq!(
        s.set_control(ControlLine::Rts, true).unwrap(),
        ControlLines {
            dtr: true,
            rts: true
        }
    );
    assert_eq!(
        s.set_control(ControlLine::Dtr, false).unwrap(),
        ControlLines {
            dtr: false,
            rts: true
        }
    );
    s.close();
    assert!(s.set_control(ControlLine::Rts, false).is_err());
    wait(&s, |b| b.status == Status::Closed);
    assert_eq!(s.control(), ControlLines::default());

    let config = Config {
        flow: FlowControl::Hardware,
        ..Config::default()
    };
    let mut s = Session::open(config).unwrap();
    wait(&s, |b| b.status == Status::Connected);
    assert!(s.set_control(ControlLine::Rts, true).is_err());
    assert_eq!(
        s.set_control(ControlLine::Dtr, true).unwrap(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    s.close();
    wait(&s, |b| b.status == Status::Closed);
}

#[test]
fn loopback_and_cancel() {
    let mut s = Session::open(Config::default()).unwrap();
    wait(&s, |b| b.status == Status::Connected);
    let data = vec![0, 255, 42, 13, 10];
    s.write(data.clone()).unwrap();
    let b = wait(&s, |b| b.rx == 5);
    assert_eq!(b.tx, 5);
    assert_eq!(&*b.events.last().unwrap().bytes, data);
    s.close();
    assert!(s.write(vec![1]).is_err());
    wait(&s, |b| b.status == Status::Closed);
}

fn demo() -> Session {
    let s = Session::open(Config::default()).unwrap();
    wait(&s, |b| b.status == Status::Connected);
    s
}

#[test]
fn loopback_two_subscribers_and_a_stalled_cursor() {
    fn assert_access<T: Send + Sync + Clone>() {}
    assert_access::<Access>();
    let s = demo();
    let a = s.access();
    assert!(a.is_demo());
    let mut readers = [a.subscribe(), a.clone().subscribe()];
    let mut slow = a.subscribe();
    let mut cursor = 0;
    let start = Instant::now();
    let mut peak = 0;
    // 144 bursts of 32 full writes. Validate terminal bytes and both paged readers.
    for burst in 0..144 {
        let mut expected = Vec::new();
        for i in 0..32 {
            let bytes = vec![(burst * 32 + i) as u8; MAX_SEND];
            expected.extend_from_slice(&bytes);
            s.write(bytes).unwrap();
        }
        let mut events = vec![];
        loop {
            let b = s.read(cursor);
            assert_eq!(b.skipped, 0);
            cursor = b.next;
            events.extend(b.events);
            if b.rx == (burst + 1) * expected.len() as u64 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(15));
            std::thread::yield_now();
        }
        peak = peak.max(events.len());
        for dir in [Direction::Rx, Direction::Tx] {
            assert!(
                events
                    .iter()
                    .filter(|e| e.dir == dir)
                    .flat_map(|e| e.bytes.iter())
                    .eq(expected.iter())
            );
        }
        for (r, limit) in readers.iter_mut().zip([7, 31]) {
            let mut offset = 0;
            while offset < events.len() {
                let b = r.read(limit).unwrap();
                assert_eq!(b.skipped, 0);
                assert!(!b.events.is_empty() && b.events.len() <= limit);
                for event in b.events {
                    let e = &events[offset];
                    assert_eq!(
                        (event.seq, event.dir, event.bytes),
                        (e.seq, e.dir, e.bytes.clone())
                    );
                    offset += 1;
                }
            }
        }
    }
    let elapsed = start.elapsed();
    let b = slow.read(1).unwrap();
    assert_eq!(b.skipped, cursor - LIMIT as u64);
    assert!(b.skipped > 0);
    assert_eq!(b.events[0].seq, b.skipped);
    assert_eq!(slow.read(LIMIT).unwrap().events.len(), LIMIT - 1);
    assert!(a.subscribe().read(1).unwrap().events.is_empty());
    eprintln!(
        "loopback 18 MiB each direction in {elapsed:?}, {:.2} MiB/s RX, peak backlog {peak}, events {cursor}, stalled skipped {}",
        18. / elapsed.as_secs_f64(),
        b.skipped
    );
}

const SECOND: Duration = Duration::from_secs(1);
#[tokio::test]
async fn exclusive_multiple_exchanges_manual_fifo_and_cancel() {
    let s = demo();
    let a = s.access();
    let mut t = a.begin("query").unwrap();
    assert!(a.begin("other").is_err());
    assert_eq!(s.owner().as_deref(), Some("query"));
    assert!(s.set_control(ControlLine::Dtr, true).is_err());
    for i in 0..32 {
        s.write(vec![i]).unwrap();
    }
    assert_eq!(s.pending(), 32);
    assert!(s.write(vec![255]).is_err());
    let reply = t
        .exchange(b"report\nresult\n".to_vec(), vec![10], SECOND)
        .await
        .unwrap();
    assert_eq!(reply, b"report\n");
    assert_eq!(
        t.exchange(vec![], vec![10], SECOND).await.unwrap(),
        b"result\n"
    );
    assert!(
        t.exchange(vec![0, 255], vec![], SECOND)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        t.exchange(vec![42], vec![255, 42], SECOND).await.unwrap(),
        [0, 255, 42]
    );
    assert_eq!(s.cancel_pending(), 32);
    s.write(vec![7]).unwrap();
    s.write(vec![8]).unwrap();
    assert_eq!(s.read(0).tx, 17);
    t.finish();
    assert_eq!(s.owner(), None);
    let b = wait(&s, |b| b.rx == 19);
    let tx: Vec<_> = b.events.iter().filter(|e| e.dir == Direction::Tx).collect();
    assert!(
        tx[..3]
            .iter()
            .all(|e| e.owner.as_deref() == Some("query") && e.transaction == Some(1))
    );
    assert_eq!(&*tx[3].bytes, &[7]);
    assert_eq!(&*tx[4].bytes, &[8]);
}

#[tokio::test]
async fn timeout_late_reply_and_drop_release_manual_queue() {
    let s = demo();
    let a = s.access();
    let mut t = a.begin("first").unwrap();
    t.set_baud_rate(57600).unwrap();
    s.write(vec![9]).unwrap();
    t.exchange(vec![1], vec![], SECOND).await.unwrap();
    assert!(
        t.exchange(vec![], vec![2], Duration::from_millis(20))
            .await
            .is_err()
    );
    assert!(s.owner().is_none());
    assert!(a.begin("early").is_err());
    assert_eq!(a.baud(), Config::default().baud);
    a.receive(b"late!");
    assert_eq!(s.pending(), 1);
    wait(&s, |b| b.rx == 7);
    let mut next = a.begin("second").unwrap();
    assert_eq!(
        next.exchange(b"new!".to_vec(), vec![b'!'], SECOND)
            .await
            .unwrap(),
        b"new!"
    );
    assert!(t.exchange(vec![3], vec![], SECOND).await.is_err());
    s.write(vec![10]).unwrap();
    drop(next);
    wait(&s, |b| b.rx == 12);
    assert!(s.owner().is_none());
}

#[tokio::test]
async fn stream_read_chunks_timeout_and_cancel_recovery() {
    let s = demo();
    let a = s.access();
    let mut t = a.begin("stream").unwrap();
    assert!(t.read(0, SECOND).await.is_err());
    assert!(t.read(MAX_READ + 1, SECOND).await.is_err());
    assert_eq!(t.read(16, Duration::from_millis(25)).await.unwrap(), None);
    // A timeout does not revoke the lease. Write in successive chunks and keep the remainder.
    t.exchange(b"abcdef".to_vec(), vec![], SECOND)
        .await
        .unwrap();
    let mut got = Vec::new();
    loop {
        match t.read(3, SECOND).await.unwrap() {
            Some(chunk) => {
                assert!(!chunk.is_empty() && chunk.len() <= 3);
                got.extend(chunk);
                if got.len() == 6 {
                    break;
                }
            }
            None => panic!("echo did not arrive"),
        }
    }
    assert_eq!(got, b"abcdef");
    for _ in 0..8 {
        s.write(vec![77]).unwrap();
    }
    drop(t);
    assert_eq!(s.owner(), None);
    // Failed leases stay quarantined; queued manual TX is not interleaved or replayed into the old one.
    assert!(a.begin("early").is_err());
    wait(&s, |b| b.tx == 14);
    assert_eq!(s.pending(), 0);
    assert!(a.begin("after").is_ok());
}

#[tokio::test]
async fn cancelled_future_releases_lease_while_transaction_survives() {
    let s = demo();
    let mut t = s.access().begin("cancel").unwrap();
    let result = tokio::time::timeout(
        Duration::from_millis(20),
        t.exchange(vec![], vec![2], SECOND),
    )
    .await;
    assert!(result.is_err());
    assert!(s.owner().is_none());
    assert!(t.exchange(vec![1], vec![], SECOND).await.is_err());
    assert_eq!(s.read(0).tx, 0);
}

#[tokio::test]
async fn disconnect_revokes_all_and_reopen_is_independent() {
    let mut s = demo();
    let a = s.access();
    let mut sub = a.subscribe();
    let mut t = a.begin("stale").unwrap();
    s.write(vec![42]).unwrap();
    let (reply, _) = tokio::join!(t.exchange(vec![], vec![1], SECOND), async {
        tokio::task::yield_now().await;
        s.close()
    });
    assert!(reply.unwrap_err().contains("失效"));
    assert_eq!(s.pending(), 0);
    let other = demo();
    assert_ne!(other.access().generation(), a.generation());
    assert!(!a.connected());
    assert!(a.begin("stale").is_err());
    assert!(sub.read(1).is_err());
    assert_eq!(other.read(0).tx, 0);
}

#[tokio::test]
async fn overflow_aborts_transaction_without_blocking_observers() {
    let s = demo();
    let a = s.access();
    let mut sub = a.subscribe();
    let mut t = a.begin("overflow").unwrap();
    t.set_baud_rate(9600).unwrap();
    for _ in 0..257 {
        a.receive(b"!");
    }
    assert_eq!(a.baud(), Config::default().baud);
    assert!(t.in_waiting().is_err());
    assert_eq!(sub.read(300).unwrap().events.len(), 257);
    assert!(s.owner().is_none());
    assert!(
        t.exchange(vec![], vec![b'!'], SECOND)
            .await
            .unwrap_err()
            .contains("溢出")
    );
}

#[tokio::test]
async fn cancellation_during_driver_write_does_not_interleave_or_retry() {
    // Drive the writer by hand to suspend it after dequeue and before acknowledgement.
    let access = Access::new(Arc::new(Mutex::new(Log::new())), true);
    access.connect();
    let mut tx = access.begin("query").unwrap();
    tx.set_baud_rate(57600).unwrap();
    access.enqueue(vec![2]).unwrap();
    let job = tokio::select! {
        job = access.next_write() => job,
        result = tx.exchange(vec![1], vec![1], SECOND) => panic!("unexpected {result:?}"),
    };
    assert_eq!(job.bytes, [1]);
    assert!(access.begin("poll").is_err());
    assert_eq!(access.baud(), 57600);
    assert!(tx.set_baud_rate(9600).is_err());
    access.written(job);
    assert_eq!(access.baud(), Config::default().baud);
    assert!(access.begin("poll").is_err());
    let manual = tokio::time::timeout(SECOND, access.next_write())
        .await
        .unwrap();
    assert_eq!(manual.bytes, [2]);
    assert!(access.begin("poll").is_err());
    access.written(manual);
    access.begin("poll").unwrap().finish();
}

#[tokio::test]
async fn transaction_line_changes_are_exclusive_and_restored() {
    let s = demo();
    wait(&s, |b| b.status == Status::Connected);
    assert_eq!(
        s.set_control(ControlLine::Dtr, true).unwrap(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    let a = s.access();
    let mut t = a.begin("owner").unwrap();
    assert!(
        s.set_control(ControlLine::Rts, true)
            .unwrap_err()
            .contains("事务")
    );
    assert_eq!(
        t.set_lines(Some(false), Some(true)).unwrap(),
        ControlLines {
            dtr: false,
            rts: true
        }
    );
    assert_eq!(
        s.control(),
        ControlLines {
            dtr: false,
            rts: true
        }
    );
    // Releasing restores the lines that existed before the lease, including on drop.
    drop(t);
    assert_eq!(
        s.control(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    tokio::time::sleep(Duration::from_millis(220)).await;
    let mut t = a.begin("owner2").unwrap();
    assert_eq!(
        t.set_lines(None, Some(true)).unwrap(),
        ControlLines {
            dtr: true,
            rts: true
        }
    );
    t.finish();
    assert_eq!(
        s.control(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    assert!(a.is_demo());
}

#[test]
fn reconnect_keeps_unread_capture_and_revokes_old_access() {
    let mut old = Session::open(Config::default()).unwrap();
    wait(&old, |b| b.status == Status::Connected);
    assert!(old.reopen().is_err());
    let access = old.access();
    let mut observer = access.subscribe();
    old.write(b"before".to_vec()).unwrap();
    let before = wait(&old, |b| b.rx == 6);
    let mut lease = access.begin("test").unwrap();
    lease.set_baud_rate(9600).unwrap();
    old.write(b"never replay".to_vec()).unwrap();
    old.close();
    wait(&old, |b| b.status == Status::Closed);
    assert!(old.reopen().is_err());
    // Inject terminal I/O failure after stopping the loopback worker.
    access.disconnect(Status::Failed("unplugged".into()));
    let next = old.reopen().unwrap();
    wait(&next, |b| b.status == Status::Connected);
    assert!(observer.read(1).is_err());
    assert_ne!(next.access().generation(), access.generation());
    assert_eq!(access.baud(), Config::default().baud);
    assert!(lease.set_baud_rate(19200).is_err());
    assert!(lease.reset_input_buffer().is_err());
    assert!(lease.in_waiting().is_err());
    assert_eq!(next.pending(), 0);
    assert_eq!(next.owner(), None);
    next.access().receive(b"after");
    let batch = next.read(0);
    assert_eq!((batch.rx, batch.tx), (11, 6));
    assert_eq!(batch.next, before.next + 1);
    let after = next.read(before.next);
    assert_eq!(after.events.len(), 1);
    assert_eq!(after.events[0].text(), "after");
    assert!(after.events[0].elapsed >= before.events.last().unwrap().elapsed);
    let mut blocks = TextBlocks::default();
    for e in batch.events.iter().filter(|e| e.dir == Direction::Rx) {
        blocks.push(e, 60000);
    }
    assert_eq!(blocks.blocks().len(), 2);
}

#[tokio::test]
async fn transaction_buffer_counts_tails_and_preserves_observers() {
    let session = demo();
    let access = session.access();
    access.receive(b"prior");
    let mut observer = access.subscribe();
    let mut t = access.begin("buffer").unwrap();
    assert_eq!(t.in_waiting().unwrap(), 0);
    access.receive(b"abc:def");
    access.receive(b"gh");
    assert_eq!(t.in_waiting().unwrap(), 9);
    assert_eq!(t.read(2, SECOND).await.unwrap().unwrap(), b"ab");
    assert_eq!(t.in_waiting().unwrap(), 7);
    assert_eq!(t.exchange(vec![], vec![b':'], SECOND).await.unwrap(), b"c:");
    assert_eq!(t.in_waiting().unwrap(), 5);
    t.reset_input_buffer().unwrap();
    assert_eq!(t.in_waiting().unwrap(), 0);
    access.receive(b"new");
    assert_eq!(t.read(32, SECOND).await.unwrap().unwrap(), b"new");
    assert_eq!(t.in_waiting().unwrap(), 0);
    let events = observer.read(10).unwrap().events;
    assert_eq!(
        events.iter().map(Event::text).collect::<Vec<_>>(),
        ["abc:def", "gh", "new"]
    );
    t.finish();
}

#[tokio::test]
async fn transaction_demo_baud_restores_on_finish_and_drop() {
    let session = Session::open(Config {
        baud: 38400,
        ..Config::default()
    })
    .unwrap();
    wait(&session, |b| b.status == Status::Connected);
    let access = session.access();
    let mut t = access.begin("speed").unwrap();
    assert!(t.set_baud_rate(0).is_err());
    t.set_baud_rate(9600).unwrap();
    t.set_baud_rate(921600).unwrap();
    assert_eq!(access.baud(), 921600);
    session.write(b"queued".to_vec()).unwrap();
    t.reset_input_buffer().unwrap();
    assert_eq!(
        t.exchange(b"ok!".to_vec(), vec![b'!'], SECOND)
            .await
            .unwrap(),
        b"ok!"
    );
    assert_eq!(session.pending(), 1);
    t.finish();
    assert_eq!(access.baud(), 38400);
    wait(&session, |b| b.rx == 9);
    let mut next = access.begin("next").unwrap();
    next.set_baud_rate(19200).unwrap();
    drop(next);
    assert_eq!(access.baud(), 38400);
}

#[tokio::test]
async fn transaction_cancel_restores_before_queued_owner() {
    let session = demo();
    let access = session.access();
    let mut first = access.begin("first").unwrap();
    first.set_baud_rate(9600).unwrap();
    let ticket = access.reserve("second").unwrap();
    access.receive(b"old");
    let cancelled = tokio::time::timeout(
        Duration::from_millis(10),
        first.exchange(vec![], vec![b'!'], SECOND),
    )
    .await;
    assert!(cancelled.is_err());
    let mut second = tokio::time::timeout(SECOND, ticket.acquire())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(access.baud(), Config::default().baud);
    assert_eq!(second.in_waiting().unwrap(), 0);
    second.set_baud_rate(57600).unwrap();
    access.receive(b"new");
    assert!(first.reset_input_buffer().is_err());
    assert!(first.set_baud_rate(4800).is_err());
    drop(first);
    assert_eq!(access.baud(), 57600);
    assert_eq!(second.in_waiting().unwrap(), 3);
    second.finish();
}
