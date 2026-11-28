//! Two GGRS sessions in one process over a real handshake on loopback, with
//! a bad network in between (30 ms latency, 10 ms jitter, 2% loss). Both
//! must end in the same state as an offline run of the same inputs.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use ggrs::{GgrsError, GgrsRequest, P2PSession, PlayerType, SessionBuilder, SessionState};
use netplay::{bind_any, host, join, random_key, Hello, JoinCode, Link, Lossy, Status, PROTOCOL};

struct Cfg;
impl ggrs::Config for Cfg {
    type Input = u8;
    type InputPredictor = ggrs::PredictRepeatLast;
    type State = Game;
    type Address = SocketAddr;
}

const FRAMES: i32 = 600;
const INPUT_DELAY: usize = 2;

/// The tiny game: a frame count and a hash of every input so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Game {
    frame: i32,
    value: u64,
}

impl Game {
    fn new() -> Game {
        Game {
            frame: 0,
            value: 0xCBF2_9CE4_8422_2325,
        }
    }

    fn advance(&mut self, p1: u8, p2: u8) {
        self.value = (self.value ^ p1 as u64).wrapping_mul(0x0100_0000_01B3);
        self.value = (self.value ^ (p2 as u64) << 8).wrapping_mul(0x0100_0000_01B3);
        self.value = self.value.rotate_left(7) ^ self.frame as u64;
        self.frame += 1;
    }
}

/// What player `p` presses when its session is at `frame`.
fn script(p: usize, frame: i32) -> u8 {
    let f = frame as u32;
    (f.wrapping_mul(2_654_435_761).rotate_left(p as u32 * 11 + 3) >> 24) as u8 ^ (f / 17) as u8
}

/// The same game played offline: input added at frame f lands on frame
/// f + delay; the first frames get the default input, 0.
fn offline(frames: i32) -> Game {
    let mut g = Game::new();
    for f in 0..frames {
        let at = f - INPUT_DELAY as i32;
        let (a, b) = if at < 0 {
            (0, 0)
        } else {
            (script(0, at), script(1, at))
        };
        g.advance(a, b);
    }
    g
}

struct Side {
    sess: P2PSession<Cfg>,
    me: usize,
    game: Game,
    /// The state after each frame, rewritten when a frame is re-simulated.
    after: HashMap<i32, Game>,
    rollbacks: u32,
}

impl Side {
    fn step(&mut self) {
        self.sess.poll_remote_clients();
        if self.sess.current_state() != SessionState::Running {
            return;
        }
        let frame = self.sess.current_frame();
        self.sess
            .add_local_input(self.me, script(self.me, frame))
            .unwrap();
        match self.sess.advance_frame() {
            Ok(requests) => {
                for r in requests {
                    match r {
                        GgrsRequest::SaveGameState { cell, frame } => {
                            assert_eq!(frame, self.game.frame);
                            cell.save(frame, Some(self.game), Some(self.game.value as u128));
                        }
                        GgrsRequest::LoadGameState { cell, frame } => {
                            self.game = cell.load().expect("a saved state");
                            assert_eq!(frame, self.game.frame);
                            self.rollbacks += 1;
                        }
                        GgrsRequest::AdvanceFrame { inputs } => {
                            self.game.advance(inputs[0].0, inputs[1].0);
                            self.after.insert(self.game.frame, self.game);
                        }
                    }
                }
            }
            // Too far ahead of the other side: wait for it.
            Err(GgrsError::PredictionThreshold) => {}
            Err(e) => panic!("player {}: {e}", self.me + 1),
        }
    }
}

fn hello(key: u32) -> Hello {
    Hello {
        protocol: PROTOCOL,
        build: "loopback".into(),
        rom: [3; 32],
        key,
        name: String::new(),
    }
}

fn connect() -> (Link, Link) {
    let hs = bind_any().unwrap();
    let port = hs.local_addr().unwrap().port();
    let key = random_key();
    let mut h = host(hs, hello(key));
    let code = JoinCode {
        public: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        lan: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        key,
    };
    let code = JoinCode::decode(&code.encode()).unwrap();
    let mut j = join(bind_any().unwrap(), &code, hello(0));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let (a, b) = (h.poll(), j.poll());
        if a == Status::Connected && b == Status::Connected {
            break;
        }
        assert!(Instant::now() < end, "handshake: {a:?} {b:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
    (h.into_link().unwrap(), j.into_link().unwrap())
}

fn session(link: Link, me: usize, seed: u64) -> Side {
    let peer = link.peer();
    let socket = Lossy::new(
        link,
        Duration::from_millis(30),
        Duration::from_millis(10),
        0.02,
        seed,
    );
    let mut b = SessionBuilder::<Cfg>::new()
        .with_num_players(2)
        .unwrap()
        .with_input_delay(INPUT_DELAY)
        .with_max_prediction_window(8)
        .with_desync_detection_mode(ggrs::DesyncDetection::On { interval: 30 });
    for p in 0..2 {
        let kind = if p == me {
            PlayerType::Local
        } else {
            PlayerType::Remote(peer)
        };
        b = b.add_player(kind, p).unwrap();
    }
    Side {
        sess: b.start_p2p_session(socket).unwrap(),
        me,
        game: Game::new(),
        after: HashMap::new(),
        rollbacks: 0,
    }
}

#[test]
fn two_sessions_agree_over_a_bad_network() {
    let (host_link, join_link) = connect();
    let mut sides = [session(host_link, 0, 1), session(join_link, 1, 2)];

    let start = Instant::now();
    // Run until frame FRAMES is confirmed on both sides and each side has
    // advanced once more since, so any rollback for it has been replayed.
    let mut done_at: [Option<i32>; 2] = [None, None];
    while done_at
        .iter()
        .zip(&sides)
        .any(|(d, s)| d.is_none_or(|f| s.sess.current_frame() <= f))
    {
        for (d, s) in done_at.iter_mut().zip(&sides) {
            if d.is_none() && s.sess.confirmed_frame() >= FRAMES {
                *d = Some(s.sess.current_frame());
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(50),
            "stuck: confirmed {} and {}",
            sides[0].sess.confirmed_frame(),
            sides[1].sess.confirmed_frame()
        );
        for s in sides.iter_mut() {
            s.step();
            for e in s.sess.events() {
                if let ggrs::GgrsEvent::DesyncDetected { frame, .. } = e {
                    panic!("desync at frame {frame}");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let want = offline(FRAMES);
    let a = sides[0].after[&FRAMES];
    let b = sides[1].after[&FRAMES];
    println!(
        "frame {FRAMES}: {:016x}; rollbacks {} and {}; {:.1} s",
        want.value,
        sides[0].rollbacks,
        sides[1].rollbacks,
        start.elapsed().as_secs_f32()
    );
    assert_eq!(a, b, "the two players disagree");
    assert_eq!(a, want, "both differ from the offline run");
    assert!(
        sides.iter().all(|s| s.rollbacks > 0),
        "the bad network should cause rollbacks"
    );
}
