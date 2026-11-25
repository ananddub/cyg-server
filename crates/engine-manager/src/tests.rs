use super::*;
use engine_bus::Bus;
use engine_config::LifecycleConfig;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[test]
fn room_registry_lifecycle_seats_hibernation_and_reap() {
    let reg = RoomRegistry::new(2);
    reg.create_room("r1", "duo", 2, false, 1_000).unwrap();
    reg.create_room("lobby", "hub", 10, true, 1_000).unwrap();

    // Max rooms = 2 enforced
    assert_eq!(
        reg.create_room("r3", "duo", 2, false, 1_000).unwrap_err(),
        ManagerError::MaxRoomsReached(2)
    );

    // Seat reservation + join
    reg.reserve_seat("r1", 1_500).unwrap();
    reg.join_peer("r1", 2_000).unwrap();
    reg.join_peer("r1", 2_100).unwrap();
    assert_eq!(
        reg.join_peer("r1", 2_200).unwrap_err(),
        ManagerError::RoomFull("r1".into())
    );

    // Hibernate & wake
    reg.leave_peer("r1", 3_000);
    reg.leave_peer("r1", 3_000);
    reg.hibernate("r1", vec![1, 2, 3, 4]).unwrap();
    let snap = reg.wake("r1", 4_000).unwrap().unwrap();
    assert_eq!(snap, vec![1, 2, 3, 4]);

    // Idle reap at t = 40_000 (36s idle >= 30s): r1 reaped, persistent lobby kept!
    let cfg = LifecycleConfig::default();
    let reaped = reg.reap_idle(40_000, &cfg);
    assert_eq!(reaped.as_slice(), ["r1"]);
    assert_eq!(reg.room_count(), 1);
    assert!(reg.get("lobby").is_some());
}

#[test]
fn thread_supervisor_and_hdrhistogram_telemetry() {
    let sup = ThreadSupervisor::new();
    let bus = Bus::new(16, 16);

    sup.spawn("sim-worker", |shutdown| {
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    sup.mark_thread("sim-worker", ThreadState::Running);
    assert_eq!(sup.state_of("sim-worker"), Some(ThreadState::Running));

    sup.request_shutdown(Some(&bus));
    assert!(bus.is_draining());
    sup.join_all();
    assert_eq!(sup.state_of("sim-worker"), Some(ThreadState::Stopped));

    let tel = TickTelemetry::new();
    for us in [100, 200, 300, 1_500] {
        tel.record_us(us);
    }
    let s = tel.summary();
    assert_eq!(s.count, 4);
    assert!(s.p50_us >= 200 && s.p99_us >= 1_500);
}

#[test]
fn seat_tickets_and_room_events_work() {
    use std::sync::{Arc, Mutex};
    let reg = RoomRegistry::new(4);
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    reg.on_event(Arc::new(move |ev| {
        ev_clone.lock().unwrap().push(ev);
    }));

    reg.create_room("arena", "pvp", 2, false, 1_000).unwrap();
    let ticket = reg.reserve_seat_ticket("arena", 1_100, 5_000).unwrap();
    assert_eq!(reg.consume_seat_ticket(&ticket.token, 2_000).unwrap(), "arena");
    assert_eq!(reg.get("arena").unwrap().connected, 1);

    // Expired ticket is reaped and releases reserved_seats
    let stale = reg.reserve_seat_ticket("arena", 2_500, 1_000).unwrap();
    assert_eq!(reg.reap_expired_seats(5_000), 1);
    assert_eq!(reg.get("arena").unwrap().reserved_seats, 0);
    assert!(reg.consume_seat_ticket(&stale.token, 5_000).is_err());

    let log = events.lock().unwrap();
    assert!(matches!(log[0], RoomEvent::Created(_)));
    assert!(matches!(log[1], RoomEvent::Updated(_)));
}
