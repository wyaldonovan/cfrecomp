//! The lobby protocol between real `LobbyNet`s over a fake relay on
//! loopback, with the clock passed in: presence, expiry, challenges and
//! their answers, the codes passed encrypted, and hostile input.

use netplay::nostr::fake_relay::FakeRelay;
use netplay::nostr::lobby::{LobbyNet, Note, Player, Signal, Status, LOBBY_D};
use netplay::nostr::{nip44, Event, Keys, Pool};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BUILD: &str = "test-build-1";

/// The test clock starts at the real time: the fake relay drops events by
/// their NIP-40 expiration against the real clock.
fn t0() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn lobby_on(r: &FakeRelay, name: &str, build: &str) -> LobbyNet {
    let mut l = LobbyNet::new(Keys::generate(), build.into(), Pool::connect(&[r.url()]));
    l.set_name(name).unwrap();
    l
}

fn lobby(r: &FakeRelay, name: &str) -> LobbyNet {
    lobby_on(r, name, BUILD)
}

/// Ticks every lobby at `now` until `done` holds (10 s at most, else
/// panics), collecting each one's notes.
fn pump(ls: &mut [&mut LobbyNet], now: u64, mut done: impl FnMut(&[&mut LobbyNet], &[Vec<Note>]) -> bool) -> Vec<Vec<Note>> {
    let mut notes = vec![Vec::new(); ls.len()];
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        for (i, l) in ls.iter_mut().enumerate() {
            notes[i].extend(l.tick(now));
        }
        if done(ls, &notes) {
            return notes;
        }
        assert!(Instant::now() < end, "timed out at {now}; notes {notes:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Ticks every lobby at `now` for `ms`, collecting notes: for things that
/// must not happen.
fn settle(ls: &mut [&mut LobbyNet], now: u64, ms: u64) -> Vec<Vec<Note>> {
    let end = Instant::now() + Duration::from_millis(ms);
    pump(ls, now, |_, _| Instant::now() >= end)
}

fn lists(l: &LobbyNet, name: &str) -> bool {
    l.players().iter().any(|p| p.name == name)
}

fn player(l: &LobbyNet, name: &str) -> Player {
    l.players().into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("{name} is not listed"))
}

/// Starts `ls` and waits until each lists every other one.
fn meet(ls: &mut [&mut LobbyNet], now: u64) {
    let names: Vec<String> = ls.iter().map(|l| l.name().to_string()).collect();
    pump(ls, now, |ls, _| ls.iter().enumerate().all(|(i, l)| names.iter().enumerate().all(|(j, n)| i == j || lists(l, n))));
}

fn challenged(notes: &[Note]) -> Vec<(String, Player)> {
    notes
        .iter()
        .filter_map(|n| match n {
            Note::Challenged { id, from } => Some((id.clone(), from.clone())),
            _ => None,
        })
        .collect()
}

fn has(notes: &[Note], want: &Note) -> bool {
    notes.contains(want)
}

fn presence_tags(build: &str, expiration: u64) -> Vec<Vec<String>> {
    vec![
        vec!["d".into(), LOBBY_D.into()],
        vec!["t".into(), build.into()],
        vec!["expiration".into(), expiration.to_string()],
    ]
}

#[test]
fn players_see_each_other_with_name_and_tag() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b, mut z, mut c) = (lobby(&r, "Alice"), lobby(&r, "Bob"), lobby(&r, "Zed"), lobby(&r, "Amy"));
    c.set_status(Status::Busy);
    meet(&mut [&mut a, &mut b, &mut z, &mut c], t);

    let bob = player(&a, "Bob");
    assert_eq!(bob.key, b.public_key());
    assert_eq!(bob.tag, format!("#{}", &b.public_key()[..4]));
    assert_eq!(bob.status, Status::Available);
    let seen: Vec<(String, Status)> = a.players().into_iter().map(|p| (p.name, p.status)).collect();
    assert_eq!(
        seen,
        vec![("Bob".into(), Status::Available), ("Zed".into(), Status::Available), ("Amy".into(), Status::Busy)],
        "available first, then by name; never yourself"
    );

    // A status change is sent at once, not at the next refresh.
    b.set_status(Status::InMatch);
    pump(&mut [&mut a, &mut b], t, |ls, _| player(ls[0], "Bob").status == Status::InMatch);
    assert_eq!(Status::InMatch.as_str(), "in a match");
    assert_eq!(Status::Available.as_str(), "available");
    assert_eq!(Status::Busy.as_str(), "busy");

    // Refreshed every 60 s, not more often.
    let bk = b.public_key();
    let count = |r: &FakeRelay| r.received().iter().filter(|e| e.kind == 30078 && e.pubkey == bk).count();
    let before = count(&r);
    settle(&mut [&mut b], t + 30, 200);
    assert_eq!(count(&r), before, "no refresh after 30 s");
    pump(&mut [&mut b, &mut a], t + 60, |_, _| count(&r) == before + 1);
    let last = r.received().into_iter().rfind(|e| e.kind == 30078 && e.pubkey == bk).unwrap();
    assert_eq!(last.tag("d"), Some(LOBBY_D));
    assert_eq!(last.tag("t"), Some(BUILD));
    let exp: u64 = last.tag("expiration").unwrap().parse().unwrap();
    assert!((t + 60 + 119..=t + 60 + 122).contains(&exp), "expires two minutes ahead: {exp} vs {}", t + 60);
    let content: serde_json::Value = serde_json::from_str(&last.content).unwrap();
    assert_eq!(content["name"], "Bob");
    assert_eq!(content["status"], "in a match");
}

#[test]
fn other_builds_are_not_listed() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b, mut x) = (lobby(&r, "Alice"), lobby(&r, "Bob"), lobby_on(&r, "Other", "another-build"));
    pump(&mut [&mut a, &mut b, &mut x], t, |ls, _| lists(ls[0], "Bob") && lists(ls[1], "Alice"));
    settle(&mut [&mut a, &mut b, &mut x], t, 200);
    assert!(!lists(&a, "Other") && !lists(&b, "Other"));
    assert!(x.players().is_empty(), "the other build sees nobody here");
    // Nor can it challenge across builds.
    let id = "cross-build".to_string();
    x.send(&a.public_key(), Signal::Challenge { id });
    let notes = settle(&mut [&mut a, &mut x], t, 300);
    assert!(challenged(&notes[0]).is_empty());
}

#[test]
fn presence_expires_without_gone() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    drop(b); // the game closed without leaving: no "gone"
    settle(&mut [&mut a], t + 119, 200);
    assert!(lists(&a, "Bob"), "still listed until the presence expires");
    a.tick(t + 120);
    assert!(!lists(&a, "Bob"), "gone once it expires");
}

#[test]
fn gone_removes_at_once() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    b.leave();
    pump(&mut [&mut a, &mut b], t, |ls, _| !lists(ls[0], "Bob"));
    let gone = r.received().into_iter().rfind(|e| e.kind == 30078 && e.pubkey == b.public_key()).unwrap();
    let content: serde_json::Value = serde_json::from_str(&gone.content).unwrap();
    assert_eq!(content["status"], "gone");
    // Leaving is for good: no more presence from b.
    let n = r.received().len();
    settle(&mut [&mut b], t + 61, 200);
    assert!(!r.received()[n..].iter().any(|e| e.pubkey == b.public_key() && e.kind == 30078));
}

#[test]
fn an_older_presence_after_gone_does_not_bring_them_back() {
    let r = FakeRelay::start();
    let t = t0();
    let kb = Keys::generate();
    let mut a = lobby(&r, "Alice");
    let mut b = LobbyNet::new(kb.clone(), BUILD.into(), Pool::connect(&[r.url()]));
    b.set_name("Bob").unwrap();
    meet(&mut [&mut a, &mut b], t);
    b.leave();
    pump(&mut [&mut a, &mut b], t, |ls, _| !lists(ls[0], "Bob"));
    let gone = r.received().into_iter().rfind(|e| e.kind == 30078 && e.pubkey == kb.public_hex()).unwrap();
    // A slower relay hands over a presence b made before leaving.
    let attacker = Pool::connect(&[r.url()]);
    wait_for(10, || attacker.connected() == 1);
    let older = Event::sign(&kb, 30078, presence_tags(BUILD, t + 121), r#"{"name":"Bob","status":"available"}"#.into(), gone.created_at - 1);
    attacker.publish(&older);
    attacker.publish(&presence_of(&Keys::generate(), "Sentinel", t));
    pump(&mut [&mut a], t, |ls, _| lists(ls[0], "Sentinel"));
    assert!(!lists(&a, "Bob"), "a presence older than the gone is ignored");
    // Coming back (a newer presence) lists them again.
    let newer = Event::sign(&kb, 30078, presence_tags(BUILD, t + 122), r#"{"name":"Bob","status":"available"}"#.into(), gone.created_at + 1);
    attacker.publish(&newer);
    pump(&mut [&mut a], t, |ls, _| lists(ls[0], "Bob"));
    attacker.shutdown();
}

#[test]
fn challenge_accept_and_codes_pass_encrypted() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    let id = a.challenge(&b.public_key()).unwrap();
    let notes = pump(&mut [&mut a, &mut b], t, |_, n| !challenged(&n[1]).is_empty());
    let (got, from) = challenged(&notes[1]).remove(0);
    assert_eq!(got, id);
    assert_eq!((from.name.as_str(), from.key.clone()), ("Alice", a.public_key()));

    b.accept(&id).unwrap();
    let bob = player(&a, "Bob");
    let want = Note::Accepted { id: id.clone(), by: bob };
    pump(&mut [&mut a, &mut b], t, |_, n| has(&n[0], &want));

    let host = "HOSTCODE-SECRET-1234567";
    let reply = "REPLYCODE-SECRET-7654321";
    a.send(&b.public_key(), Signal::HostCode { id: id.clone(), code: host.into() });
    let want = Note::HostCode { id: id.clone(), code: host.into() };
    pump(&mut [&mut a, &mut b], t, |_, n| has(&n[1], &want));
    b.send(&a.public_key(), Signal::ReplyCode { id: id.clone(), code: reply.into() });
    let want = Note::ReplyCode { id: id.clone(), code: reply.into() };
    pump(&mut [&mut a, &mut b], t, |_, n| has(&n[0], &want));

    let all = r.received();
    let signals: Vec<&Event> = all.iter().filter(|e| e.kind == 21078).collect();
    assert!(signals.len() >= 4, "challenge, accept and two codes went as signals");
    for e in &all {
        let text = serde_json::to_string(e).unwrap();
        assert!(!text.contains("SECRET") && !text.contains("challenge") && !text.contains("accept"), "plain text on the relay: {text}");
    }
    for e in &signals {
        let to = e.tag("p").unwrap();
        assert!(to == a.public_key() || to == b.public_key());
    }
    assert!(r.events().iter().all(|e| e.kind != 21078), "signals are ephemeral");

    // A code for a challenge nobody accepted is not passed on.
    a.send(&b.public_key(), Signal::HostCode { id: "made-up".into(), code: "x".into() });
    let notes = settle(&mut [&mut a, &mut b], t, 300);
    assert!(!notes[1].iter().any(|n| matches!(n, Note::HostCode { id, .. } if id == "made-up")));
}

/// Meets `a` and `b`, `a` challenges, `b` accepts: the id, accepted on both.
fn accepted(a: &mut LobbyNet, b: &mut LobbyNet, t: u64) -> String {
    meet(&mut [a, b], t);
    let id = a.challenge(&b.public_key()).unwrap();
    pump(&mut [a, b], t, |_, n| !challenged(&n[1]).is_empty());
    b.accept(&id).unwrap();
    pump(&mut [a, b], t, |_, n| n[0].iter().any(|m| matches!(m, Note::Accepted { id: i, .. } if *i == id)));
    id
}

#[test]
fn an_accepted_challenge_ends_after_a_minute_with_a_note() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    let id = accepted(&mut a, &mut b, t);
    let notes = settle(&mut [&mut a, &mut b], t + 59, 200);
    assert!(notes.iter().all(|n| n.is_empty()), "still on at 59 s: {notes:?}");
    let notes = settle(&mut [&mut a, &mut b], t + 60, 200);
    let gone = Note::ChallengeGone { id: id.clone() };
    assert_eq!(notes[0], vec![gone.clone()], "the challenger is told");
    assert_eq!(notes[1], vec![gone], "and the one who accepted");
    // Over: codes for it are not taken.
    a.send(&b.public_key(), Signal::HostCode { id: id.clone(), code: "late".into() });
    let notes = settle(&mut [&mut a, &mut b], t + 60, 300);
    assert!(notes[1].is_empty(), "{:?}", notes[1]);
}

#[test]
fn end_challenge_tells_the_other_side() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    let id = accepted(&mut a, &mut b, t);
    // The connection after the accept failed on b's side: b ends it.
    b.end_challenge(&id);
    let notes = pump(&mut [&mut a, &mut b], t, |_, n| has(&n[0], &Note::ChallengeGone { id: id.clone() }));
    assert!(notes[1].is_empty(), "no note for the side that ended it: {:?}", notes[1]);
    // Forgotten on both sides: codes for it are not taken.
    a.send(&b.public_key(), Signal::HostCode { id: id.clone(), code: "x".into() });
    b.send(&a.public_key(), Signal::ReplyCode { id: id.clone(), code: "y".into() });
    let notes = settle(&mut [&mut a, &mut b], t, 300);
    assert!(notes.iter().all(|n| n.is_empty()), "{notes:?}");
    // Ending an id that is not on sends nothing.
    let n = r.received().len();
    a.end_challenge(&id);
    a.end_challenge("never-made");
    settle(&mut [&mut a, &mut b], t, 200);
    assert!(!r.received()[n..].iter().any(|e| e.kind == 21078), "nothing sent for ids that are over");
}

#[test]
fn decline_cancel_and_timeout() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    let bk = b.public_key();

    // Declined.
    let id = a.challenge(&bk).unwrap();
    pump(&mut [&mut a, &mut b], t, |_, n| !challenged(&n[1]).is_empty());
    b.decline(&id);
    let want = Note::Declined { id: id.clone(), busy: false };
    pump(&mut [&mut a, &mut b], t, |_, n| has(&n[0], &want));
    assert!(a.challenge(&bk).is_ok_and(|i| {
        a.cancel(&i);
        true
    }), "free to challenge again once declined");
    // That one went within 10 s of the first: not even looked at.
    let notes = settle(&mut [&mut a, &mut b], t, 300);
    assert!(challenged(&notes[1]).is_empty() && notes[1].is_empty(), "{:?}", notes[1]);

    // Cancelled by the challenger.
    let t1 = t + 11;
    settle(&mut [&mut a, &mut b], t1, 50);
    let id = a.challenge(&bk).unwrap();
    pump(&mut [&mut a, &mut b], t1, |_, n| challenged(&n[1]).iter().any(|(i, _)| *i == id));
    a.cancel(&id);
    let want = Note::ChallengeGone { id: id.clone() };
    pump(&mut [&mut a, &mut b], t1, |_, n| has(&n[1], &want));
    assert!(b.accept(&id).is_err(), "a cancelled challenge cannot be accepted");

    // Unanswered for 30 s: declined on both sides, once each.
    let t2 = t + 22;
    settle(&mut [&mut a, &mut b], t2, 50);
    let id = a.challenge(&bk).unwrap();
    pump(&mut [&mut a, &mut b], t2, |_, n| challenged(&n[1]).iter().any(|(i, _)| *i == id));
    let notes = settle(&mut [&mut a, &mut b], t2 + 29, 200);
    assert!(notes.iter().all(|n| n.is_empty()), "not yet at 29 s: {notes:?}");
    let notes = settle(&mut [&mut a, &mut b], t2 + 30, 400);
    assert_eq!(notes[0], vec![Note::Declined { id: id.clone(), busy: false }]);
    assert_eq!(notes[1], vec![Note::ChallengeGone { id: id.clone() }]);
    assert!(b.accept(&id).is_err());
    assert!(a.challenge(&bk).is_ok(), "free to challenge again after a timeout");
}

#[test]
fn a_second_challenge_is_answered_busy() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b, mut c) = (lobby(&r, "Alice"), lobby(&r, "Bob"), lobby(&r, "Cat"));
    meet(&mut [&mut a, &mut b, &mut c], t);
    let first = a.challenge(&c.public_key()).unwrap();
    pump(&mut [&mut a, &mut b, &mut c], t, |_, n| !challenged(&n[2]).is_empty());
    let second = b.challenge(&c.public_key()).unwrap();
    let want = Note::Declined { id: second.clone(), busy: true };
    let notes = pump(&mut [&mut a, &mut b, &mut c], t, |_, n| has(&n[1], &want));
    assert!(challenged(&notes[2]).is_empty(), "the second is not shown");
    assert!(c.accept(&first).is_ok(), "the first still stands");

    // Not available (in a match): every challenge is answered busy.
    let mut d = lobby(&r, "Dan");
    meet(&mut [&mut a, &mut d], t);
    d.set_status(Status::InMatch);
    pump(&mut [&mut a, &mut d], t, |ls, _| player(ls[0], "Dan").status == Status::InMatch);
    assert!(a.challenge(&d.public_key()).is_err(), "only available players can be challenged");
    let n = r.received().len();
    a.send(&d.public_key(), Signal::Challenge { id: "anyway".into() });
    let (ak, dk) = (a.public_key(), d.public_key());
    let notes = pump(&mut [&mut a, &mut d], t, |_, _| {
        r.received()[n..].iter().any(|e| e.kind == 21078 && e.pubkey == dk && e.tag("p") == Some(ak.as_str()))
    });
    assert!(challenged(&notes[1]).is_empty(), "answered (busy), not shown");
}

#[test]
fn crossed_challenges_keep_the_lower_key() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    let ida = a.challenge(&b.public_key()).unwrap();
    let idb = b.challenge(&a.public_key()).unwrap();
    let (lo, hi, lo_id, hi_id) = if a.public_key() < b.public_key() { (0, 1, ida, idb) } else { (1, 0, idb, ida) };
    let notes = pump(&mut [&mut a, &mut b], t, |_, n| !challenged(&n[hi]).is_empty());
    let notes2 = settle(&mut [&mut a, &mut b], t, 300);
    let all: Vec<Vec<Note>> = notes.into_iter().zip(notes2).map(|(mut x, y)| {
        x.extend(y);
        x
    }).collect();
    assert_eq!(challenged(&all[hi]).iter().map(|(i, _)| i.clone()).collect::<Vec<_>>(), vec![lo_id.clone()]);
    assert!(has(&all[hi], &Note::ChallengeGone { id: hi_id.clone() }), "the higher key's own challenge is dropped");
    assert!(challenged(&all[lo]).is_empty(), "the lower key's challenge stands, it is not challenged back");
    assert!(!all[lo].iter().any(|n| matches!(n, Note::Declined { .. })), "{:?}", all[lo]);

    let ls: [&mut LobbyNet; 2] = [&mut a, &mut b];
    let [x, y] = ls;
    let (low, high) = if lo == 0 { (x, y) } else { (y, x) };
    high.accept(&lo_id).unwrap();
    pump(&mut [low, high], t, |_, n| n[0].iter().any(|m| matches!(m, Note::Accepted { id, .. } if *id == lo_id)));
}

#[test]
fn one_challenge_per_ten_seconds_per_sender() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut b, mut c) = (lobby(&r, "Bob"), lobby(&r, "Cat"));
    meet(&mut [&mut b, &mut c], t);
    for i in 0..20 {
        b.send(&c.public_key(), Signal::Challenge { id: format!("flood-{i}") });
    }
    let notes = pump(&mut [&mut b, &mut c], t, |_, n| !challenged(&n[1]).is_empty());
    let notes2 = settle(&mut [&mut b, &mut c], t, 400);
    let shown: Vec<String> = challenged(&notes[1]).into_iter().chain(challenged(&notes2[1])).map(|(i, _)| i).collect();
    assert_eq!(shown, vec!["flood-0".to_string()], "one shown");
    assert!(notes[0].is_empty() && notes2[0].is_empty(), "and the rest not even answered");
    c.decline("flood-0");

    b.send(&c.public_key(), Signal::Challenge { id: "at-5s".into() });
    let notes = settle(&mut [&mut b, &mut c], t + 5, 400);
    assert!(challenged(&notes[1]).is_empty(), "still within 10 s");
    b.send(&c.public_key(), Signal::Challenge { id: "at-11s".into() });
    let notes = pump(&mut [&mut b, &mut c], t + 11, |_, n| !challenged(&n[1]).is_empty());
    assert_eq!(challenged(&notes[1])[0].0, "at-11s");
}

#[test]
fn hidden_players_are_ignored() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);
    a.hide(&b.public_key());
    assert!(!lists(&a, "Bob"));
    b.set_status(Status::Busy);
    b.set_status(Status::Available);
    b.send(&a.public_key(), Signal::Challenge { id: "from-hidden".into() });
    let notes = settle(&mut [&mut a, &mut b], t, 400);
    assert!(!lists(&a, "Bob"), "a new presence does not bring them back");
    assert!(notes[0].is_empty(), "nothing from a hidden player: {:?}", notes[0]);
    assert!(notes[1].is_empty(), "and no answer to them: {:?}", notes[1]);
    assert!(a.challenge(&b.public_key()).is_err());

    // A pending challenge from someone hidden goes away.
    let mut c = lobby(&r, "Cat");
    meet(&mut [&mut a, &mut c], t);
    let id = c.challenge(&a.public_key()).unwrap();
    pump(&mut [&mut a, &mut c], t, |_, n| !challenged(&n[0]).is_empty());
    a.set_hidden(vec![b.public_key(), c.public_key()]);
    assert!(a.accept(&id).is_err());
    assert!(has(&a.tick(t), &Note::ChallengeGone { id }));

    // Unhidden, they come back with their next presence.
    a.set_hidden(vec![]);
    b.set_status(Status::Busy);
    pump(&mut [&mut a, &mut b], t, |ls, _| lists(ls[0], "Bob"));
}

#[test]
fn stale_signals_are_ignored() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    // b's clock runs 61 s ahead of a's: presence still counts by its
    // expiration (a's lasts until t + 120 on b's clock too)... b first
    // subscribes at t, so the relay's `since` does not do the filtering.
    b.tick(t);
    let end = Instant::now() + Duration::from_secs(10);
    while !(lists(&a, "Bob") && lists(&b, "Alice")) {
        assert!(Instant::now() < end, "they never met");
        a.tick(t);
        b.tick(t + 61);
        std::thread::sleep(Duration::from_millis(10));
    }
    // ...but a signal made 61 s ago is ignored.
    let id = a.challenge(&b.public_key()).unwrap();
    let mut notes = Vec::new();
    let end = Instant::now() + Duration::from_millis(500);
    while Instant::now() < end {
        a.tick(t);
        notes.extend(b.tick(t + 61));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(challenged(&notes).is_empty(), "a challenge sent 61 s ago (by b's clock) is not shown");
    a.cancel(&id);

    // 60 s old is still fine.
    let id = {
        a.tick(t + 1);
        a.challenge(&b.public_key()).unwrap()
    };
    let end = Instant::now() + Duration::from_secs(10);
    let mut notes = Vec::new();
    while challenged(&notes).is_empty() {
        assert!(Instant::now() < end, "the 60 s old challenge never came");
        a.tick(t + 1);
        notes.extend(b.tick(t + 61));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(challenged(&notes)[0].0, id);
}

#[test]
fn late_accept_after_timeout_is_refused() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Bob"));
    meet(&mut [&mut a, &mut b], t);

    // The challenged game ticks on and sees the challenge lapse: accepting
    // after that is refused at once.
    let id = a.challenge(&b.public_key()).unwrap();
    pump(&mut [&mut a, &mut b], t, |_, n| !challenged(&n[1]).is_empty());
    let notes = settle(&mut [&mut a, &mut b], t + 30, 300);
    assert!(has(&notes[1], &Note::ChallengeGone { id: id.clone() }));
    assert!(b.accept(&id).is_err());

    // The challenged game stopped ticking (its clock stands still) and
    // accepts late: the challenger has given up and refuses, and the
    // accept never becomes a match.
    let t1 = t + 40;
    settle(&mut [&mut a, &mut b], t1, 50);
    let id = a.challenge(&b.public_key()).unwrap();
    pump(&mut [&mut a, &mut b], t1, |_, n| !challenged(&n[1]).is_empty());
    let notes_a = settle(&mut [&mut a], t1 + 31, 200);
    assert!(has(&notes_a[0], &Note::Declined { id: id.clone(), busy: false }));
    b.accept(&id).ok();
    let notes = pump(&mut [&mut a, &mut b], t1 + 31, |_, n| has(&n[1], &Note::ChallengeGone { id: id.clone() }));
    let notes2 = settle(&mut [&mut a, &mut b], t1 + 31, 300);
    assert!(
        !notes[0].iter().chain(notes2[0].iter()).any(|n| matches!(n, Note::Accepted { .. })),
        "the challenger never sees a late accept as accepted"
    );
    // Codes for it are not taken either.
    a.send(&b.public_key(), Signal::HostCode { id: id.clone(), code: "late".into() });
    let notes = settle(&mut [&mut a, &mut b], t1 + 31, 300);
    assert!(!notes[1].iter().any(|n| matches!(n, Note::HostCode { .. })));

    // The late accept above was answered with a cancel (an id of ours that
    // ended), so the other side does not wait on it...
    let (ak, bk) = (a.public_key(), b.public_key());
    let to_b = |r: &FakeRelay, from: usize| r.received()[from..].iter().filter(|e| e.kind == 21078 && e.pubkey == ak && e.tag("p") == Some(bk.as_str())).count();
    let n = r.received().len();
    // ...but an accept for a challenge never made is not answered at all:
    // answering strangers' made-up ids would let them make us sign and
    // send on demand.
    b.send(&a.public_key(), Signal::Accept { id: "never-made".into() });
    let notes = settle(&mut [&mut a, &mut b], t1 + 31, 400);
    assert_eq!(to_b(&r, n), 0, "no answer to an id that was never ours");
    assert!(!notes[0].iter().any(|n| matches!(n, Note::Accepted { .. })));
}

/// A presence for `k` on BUILD, available, made at `t`.
fn presence_of(k: &Keys, name: &str, t: u64) -> Event {
    let content = serde_json::json!({"name": name, "status": "available"}).to_string();
    Event::sign(k, 30078, presence_tags(BUILD, t + 120), content, t)
}

fn wait_for(secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Publishes in order, 50 at a time, waiting for the relay to have each
/// batch: a pool keeps at most 100 unsent messages (dropping the oldest),
/// and on a slow machine its writer falls behind a loop of publishes.
fn publish_paced(p: &Pool, r: &FakeRelay, events: impl IntoIterator<Item = Event>) {
    let events: Vec<Event> = events.into_iter().collect();
    let start = r.received().len();
    let mut sent = 0;
    for chunk in events.chunks(50) {
        for e in chunk {
            p.publish(e);
        }
        sent += chunk.len();
        wait_for(20, || r.received().len() >= start + sent);
    }
}

#[test]
fn a_flood_of_signals_costs_little_and_is_not_answered() {
    let r = FakeRelay::start();
    let t = t0();
    let mut a = lobby(&r, "Alice");
    let ak = a.public_key();
    let attacker = Pool::connect(&[r.url()]);
    wait_for(10, || attacker.connected() == 1);
    let k = Keys::generate();
    attacker.publish(&presence_of(&k, "Mallory", t));
    pump(&mut [&mut a], t, |ls, _| lists(ls[0], "Mallory"));
    let before = a.work();
    let n = r.received().len();
    let mut ids = Vec::new();
    let mut flood = Vec::new();
    for i in 0..300 {
        let plain = serde_json::to_string(&Signal::Accept { id: format!("forged-{i:03}") }).unwrap();
        let e = Event::sign(&k, 21078, vec![vec!["p".into(), ak.clone()]], nip44::encrypt(&k, &ak, &plain).unwrap(), t);
        ids.push(e.id.clone());
        flood.push(e);
    }
    publish_paced(&attacker, &r, flood);
    wait_for(20, || {
        let got = r.received();
        ids.iter().all(|id| got.iter().any(|e| e.id == *id))
    });
    // Every forged signal reaches a's pool; tick until they are all taken in.
    let mut slowest = Duration::ZERO;
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        let s = Instant::now();
        assert!(a.tick(t).is_empty());
        slowest = slowest.max(s.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("slowest tick under the flood: {slowest:?}");
    let w = a.work();
    let answers = r.received()[n..].iter().filter(|e| e.pubkey == ak && e.kind == 21078).count();
    assert_eq!(answers, 0, "a made-up accept is never answered");
    assert!(w.events - before.events >= 300, "every signal was looked at: {w:?}");
    assert!(w.decrypts - before.decrypts <= 6, "at most 6 signals per sender per 10 s are opened: {w:?}");
    assert!(w.conversation_keys - before.conversation_keys <= 1, "one ECDH per peer, kept: {w:?}");
    assert_eq!(w.signed, before.signed, "nothing signed for them: {w:?}");
    assert!(slowest < Duration::from_millis(50), "slowest tick {slowest:?}");

    // Ten seconds on, the sender is heard again (a real challenge works).
    let mut b = LobbyNet::new(k.clone(), BUILD.into(), Pool::connect(&[r.url()]));
    b.set_name("Mallory").unwrap();
    meet(&mut [&mut a, &mut b], t + 11);
    let id = b.challenge(&ak).unwrap();
    pump(&mut [&mut a, &mut b], t + 11, |_, n| challenged(&n[0]).iter().any(|(i, _)| *i == id));
    attacker.shutdown();
}

#[test]
fn presence_over_256_bytes_is_not_even_parsed() {
    let r = FakeRelay::start();
    let t = t0();
    let mut a = lobby(&r, "Alice");
    let attacker = Pool::connect(&[r.url()]);
    wait_for(10, || attacker.connected() == 1);
    pump(&mut [&mut a], t, |ls, _| ls[0].relays_connected() == 1);
    let big = Keys::generate();
    let content = serde_json::json!({"name": "Big", "status": "available", "pad": "p".repeat(300)}).to_string();
    assert!(content.len() > 256);
    attacker.publish(&Event::sign(&big, 30078, presence_tags(BUILD, t + 120), content, t));
    let fits = Keys::generate();
    let content = serde_json::json!({"name": "Fits", "status": "available", "pad": "p".repeat(200)}).to_string();
    assert!(content.len() <= 256);
    attacker.publish(&Event::sign(&fits, 30078, presence_tags(BUILD, t + 120), content, t));
    let before = a.work().presences_parsed;
    // One relay keeps the order: once "Fits" is listed, "Big" was looked at.
    pump(&mut [&mut a], t, |ls, _| lists(ls[0], "Fits"));
    assert!(!lists(&a, "Big"), "over 256 bytes: not listed");
    assert_eq!(a.work().presences_parsed - before, 1, "and not parsed: {:?}", a.work());
    attacker.shutdown();
}

#[test]
fn with_1000_known_a_new_presence_is_not_parsed() {
    let r = FakeRelay::start();
    let t = t0();
    let mut a = lobby(&r, "Alice");
    let attacker = Pool::connect(&[r.url()]);
    wait_for(10, || attacker.connected() == 1);
    pump(&mut [&mut a], t, |ls, _| ls[0].relays_connected() == 1);
    let keys: Vec<Keys> = (0..1000).map(|_| Keys::generate()).collect();
    publish_paced(
        &attacker,
        &r,
        keys.iter().enumerate().map(|(i, k)| Event::sign(k, 30078, presence_tags(BUILD, t + 120), format!(r#"{{"name":"s{i:04}","status":"busy"}}"#), t)),
    );
    // Known once the last of them changed name (one relay keeps the order).
    let last = &keys[999];
    attacker.publish(&Event::sign(last, 30078, presence_tags(BUILD, t + 120), r#"{"name":"Last","status":"busy"}"#.into(), t + 1));
    pump(&mut [&mut a], t, |ls, _| ls[0].players().iter().any(|p| p.name == "Last"));
    let before = a.work().presences_parsed;
    let mut later: Vec<Event> = (0..50).map(|_| presence_of(&Keys::generate(), "Newcomer", t)).collect();
    later.push(Event::sign(last, 30078, presence_tags(BUILD, t + 120), r#"{"name":"Later","status":"busy"}"#.into(), t + 2));
    publish_paced(&attacker, &r, later);
    pump(&mut [&mut a], t, |ls, _| ls[0].players().iter().any(|p| p.name == "Later"));
    assert_eq!(a.work().presences_parsed - before, 1, "only the known player's refresh is parsed: {:?}", a.work());
    attacker.shutdown();
}

#[test]
fn players_we_played_or_challenged_are_listed_first() {
    let r = FakeRelay::start();
    let t = t0();
    let (mut a, mut b) = (lobby(&r, "Alice"), lobby(&r, "Zed"));
    meet(&mut [&mut a, &mut b], t);
    let id = a.challenge(&b.public_key()).unwrap();
    pump(&mut [&mut a, &mut b], t, |_, n| !challenged(&n[1]).is_empty());
    b.decline(&id);
    pump(&mut [&mut a, &mut b], t, |_, n| has(&n[0], &Note::Declined { id: id.clone(), busy: false }));
    // 205 others, all sorting before "Zed", push past the 200 listed.
    let attacker = Pool::connect(&[r.url()]);
    let keys: Vec<Keys> = (0..205).map(|_| Keys::generate()).collect();
    publish_paced(&attacker, &r, keys.iter().enumerate().map(|(i, k)| presence_of(k, &format!("Aaa{i:03}"), t)));
    let last = keys[204].public_hex();
    wait_for(20, || r.events().iter().any(|e| e.pubkey == last));
    settle(&mut [&mut a, &mut b], t, 1500);
    let ps = a.players();
    assert_eq!(ps.len(), 200);
    assert_eq!(ps[0].key, b.public_key(), "the player we challenged comes first: {:?}", &ps[..3]);
    attacker.shutdown();
}

#[test]
fn at_most_64_events_are_taken_in_per_tick() {
    let r = FakeRelay::start();
    let t = t0();
    let attacker = Pool::connect(&[r.url()]);
    let keys: Vec<Keys> = (0..200).map(|_| Keys::generate()).collect();
    publish_paced(&attacker, &r, keys.iter().enumerate().map(|(i, k)| presence_of(k, &format!("p{i:03}"), t)));
    wait_for(20, || r.events().len() == 200);
    let mut a = lobby(&r, "Alice");
    a.tick(t); // subscribes: the 200 stored presences come back
    wait_for(10, || a.relays_connected() == 1);
    std::thread::sleep(Duration::from_millis(1000));
    let before = a.work().events;
    a.tick(t);
    let first = a.players().len();
    assert!(a.work().events - before <= 64, "{:?}", a.work());
    assert!((1..=64).contains(&first), "one tick took in {first}");
    // The rest wait for later ticks, none lost.
    let mut ticks = 1;
    while a.players().len() < 200 {
        assert!(ticks < 20, "only {} listed", a.players().len());
        let n = a.players().len();
        a.tick(t);
        assert!(a.players().len() - n <= 64);
        ticks += 1;
    }
    attacker.shutdown();
}

#[test]
fn hostile_names_are_cleaned() {
    let r = FakeRelay::start();
    let t = t0();
    let mut a = lobby(&r, "Alice");
    assert!(a.set_name("ab").is_err(), "too short");
    assert!(a.set_name(&"a".repeat(17)).is_err(), "too long");
    assert!(a.set_name("Bad\nName").is_err(), "control characters");
    assert!(a.set_name("\u{202e}Evil").is_err(), "direction overrides");
    assert!(a.set_name("Al\u{e9}x \u{6f22}").is_ok(), "printable non-ASCII is fine");
    assert_eq!(a.name(), "Al\u{e9}x \u{6f22}");
    a.set_name("Alice").unwrap();

    let attacker = Pool::connect(&[r.url()]);
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (serde_json::json!("Bad\u{0}\u{7}Na\u{1b}[31mme\n"), "BadNa[31mme"),
        (serde_json::json!("x".repeat(100)), "xxxxxxxxxxxxxxxx"),
        (serde_json::json!("\u{202e}evil\u{200b}"), "evil"),
        (serde_json::json!(""), "player"),
        (serde_json::json!("\u{1}\u{2}\u{3}"), "player"),
        (serde_json::json!(12345), "player"),
        (serde_json::json!("  spaced  "), "spaced"),
        (serde_json::json!("\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}"), "\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}"),
    ];
    let mut keys = Vec::new();
    for (name, _) in &cases {
        let k = Keys::generate();
        let content = serde_json::json!({"name": name, "status": "available"}).to_string();
        attacker.publish(&Event::sign(&k, 30078, presence_tags(BUILD, t + 120), content, t));
        keys.push(k.public_hex());
    }
    pump(&mut [&mut a], t, |ls, _| keys.iter().all(|k| ls[0].players().iter().any(|p| p.key == *k)));
    for ((_, want), k) in cases.iter().zip(&keys) {
        let p = a.players().into_iter().find(|p| p.key == *k).unwrap();
        assert_eq!(p.name, *want);
        assert!(p.name.chars().count() <= 16);
    }

    // At most 200 listed.
    let mut last = String::new();
    let mut many = Vec::new();
    for i in 0..210 {
        let k = Keys::generate();
        let content = serde_json::json!({"name": format!("p{i:03}"), "status": "busy"}).to_string();
        many.push(Event::sign(&k, 30078, presence_tags(BUILD, t + 120), content, t));
        last = k.public_hex();
    }
    publish_paced(&attacker, &r, many);
    let sentinel = Keys::generate();
    attacker.publish(&Event::sign(&sentinel, 30078, presence_tags(BUILD, t + 120), r#"{"name":"Zz","status":"available"}"#.into(), t));
    pump(&mut [&mut a], t, |ls, _| ls[0].players().iter().any(|p| p.key == sentinel.public_hex()));
    assert!(!a.players().iter().any(|p| p.key == last), "the 201st and later are not listed");
    assert_eq!(a.players().len(), 200);
    assert!(a.players()[0].status == Status::Available);
    attacker.shutdown();
}

#[test]
fn shutdown_does_not_block_and_still_says_gone() {
    let r = FakeRelay::start();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_url = format!("ws://127.0.0.1:{}", silent.local_addr().unwrap().port());
    let t = t0();
    let mut a = LobbyNet::new(Keys::generate(), BUILD.into(), Pool::connect(&[r.url(), silent_url]));
    a.set_name("Alice").unwrap();
    let ak = a.public_key();
    pump(&mut [&mut a], t, |ls, _| ls[0].relays_connected() == 1);
    let said = |r: &FakeRelay, status: &str| {
        r.received().iter().any(|e| e.kind == 30078 && e.pubkey == ak && serde_json::from_str::<serde_json::Value>(&e.content).unwrap()["status"] == status)
    };
    let end = Instant::now() + Duration::from_secs(10);
    while !said(&r, "available") {
        assert!(Instant::now() < end, "presence never sent");
        a.tick(t);
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    a.shutdown();
    assert!(started.elapsed() < Duration::from_millis(100), "shutdown blocks the game: {:?}", started.elapsed());
    let end = Instant::now() + Duration::from_secs(5);
    while !said(&r, "gone") {
        assert!(Instant::now() < end, "gone never sent");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(silent);
}

/// A small deterministic generator for the fuzz test.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
    fn junk(&mut self, n: usize) -> String {
        let alphabet: Vec<char> = "{}[]\":,\\ \u{0}\u{7f}\u{202e}a1-typeidcodechallengeacceptbusy\u{6f22}".chars().collect();
        (0..self.next() as usize % n).map(|_| *self.pick(&alphabet)).collect()
    }
}

#[test]
fn fuzz_lobby_events_never_panic() {
    let r = FakeRelay::start();
    let t = t0();
    let mut a = lobby(&r, "Alice");
    let me = a.public_key();
    let attacker = Pool::connect(&[r.url()]);
    // Both connected and a subscribed (its own presence came back) before
    // the cases go out: queued while connecting, most would be dropped.
    wait_for(10, || attacker.connected() == 1);
    pump(&mut [&mut a], t, |ls, _| ls[0].relays_connected() == 1 && ls[0].work().events > 0);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let keys: Vec<Keys> = (0..8).map(|_| Keys::generate()).collect();
    let n = 400;
    for i in 0..n {
        let k = rng.pick(&keys).clone();
        let created = match rng.next() % 4 {
            0 => t,
            1 => t.wrapping_sub(rng.next() % 1000),
            2 => t + rng.next() % 1000,
            _ => rng.next(),
        };
        let expiration = rng.pick(&["", "0", "-1", "18446744073709551615", "nope", "1e9"]).to_string();
        let expiration = if expiration.is_empty() { (t + rng.next() % 300).to_string() } else { expiration };
        let e = if rng.next() % 2 == 0 {
            let mut tags = vec![
                vec!["d".to_string(), rng.pick(&[LOBBY_D, "other", ""]).to_string()],
                vec!["t".to_string(), rng.pick(&[BUILD, "x"]).to_string()],
                vec!["expiration".to_string(), expiration],
            ];
            if rng.next() % 5 == 0 {
                tags.push(vec![]);
            }
            let status = rng.pick(&["available", "in a match", "busy", "gone", "", "AVAILABLE"]).to_string();
            let content = match rng.next() % 4 {
                0 => serde_json::json!({"name": rng.junk(40), "status": status}).to_string(),
                1 => serde_json::json!({"status": status}).to_string(),
                2 => serde_json::json!([1, 2, {"name": null}]).to_string(),
                _ => rng.junk(200),
            };
            Event::sign(&k, 30078, tags, content, created)
        } else {
            let to = if rng.next() % 4 == 0 { Keys::generate().public_hex() } else { me.clone() };
            let id = rng.pick(&["", "x", &"i".repeat(300), "dup"]).to_string();
            let plain = match rng.next() % 6 {
                0 => serde_json::json!({"type": "challenge", "id": id}).to_string(),
                1 => serde_json::json!({"type": rng.pick(&["accept", "decline", "cancel", "host_code", "reply_code"]), "id": id, "code": rng.junk(100), "busy": rng.next() % 2 == 0}).to_string(),
                2 => serde_json::json!({"type": "decline", "id": id, "busy": "yes"}).to_string(),
                3 => format!("{}{}", "[".repeat(200), "]".repeat(200)),
                _ => rng.junk(300),
            };
            let content = match rng.next() % 4 {
                0 => rng.junk(120),
                1 => nip44::encrypt(&Keys::generate(), &me, &plain).unwrap_or_default(), // not from the signer
                _ => nip44::encrypt(&k, &to, &plain).unwrap_or_default(),
            };
            let mut tags = vec![vec!["p".to_string(), to]];
            if rng.next() % 6 == 0 {
                tags = vec![vec!["p".to_string()]];
            }
            Event::sign(&k, 21078, tags, content, created)
        };
        attacker.publish(&e);
        if i % 50 == 0 {
            a.tick(t + (i as u64 % 3));
        }
    }
    let sentinel = Keys::generate();
    attacker.publish(&Event::sign(&sentinel, 30078, presence_tags(BUILD, t + 120), r#"{"name":"Sentinel","status":"available"}"#.into(), t));
    let notes = pump(&mut [&mut a], t, |ls, _| lists(ls[0], "Sentinel"));
    let from_attacker = r.received().iter().filter(|e| keys.iter().any(|k| k.public_hex() == e.pubkey)).count();
    assert_eq!(from_attacker, n, "every fuzz case reached the relay");
    assert!(a.work().decrypts > 0 && a.work().presences_parsed > 0, "and the lobby looked at them: {:?}", a.work());
    // Whatever came through is well formed and bounded.
    for p in a.players() {
        assert!(!p.name.is_empty() && p.name.chars().count() <= 16 && !p.name.chars().any(char::is_control));
        assert!(p.tag.starts_with('#') && p.tag.len() == 5);
    }
    assert!(a.players().len() <= 200);
    for n in &notes[0] {
        if let Note::Challenged { id, .. } = n {
            assert!(!id.is_empty() && id.len() <= 64, "{id}");
        }
    }
    // And the lobby still works afterwards.
    a.tick(t + 200);
    assert!(a.relays_connected() == 1);
    attacker.shutdown();
}
