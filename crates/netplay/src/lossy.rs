//! A socket wrapper that makes a network worse on purpose, for testing:
//! added latency, jitter and packet loss on everything sent.

use std::time::{Duration, Instant};

use ggrs::{Message, NonBlockingSocket};

/// Wraps a GGRS socket. Each sent packet is dropped with probability `loss`,
/// otherwise held back for `latency` plus up to `jitter` (so packets can
/// arrive out of order, as on the internet). Held packets go out when the
/// wrapper is next used, which GGRS does every poll. The random choices come
/// from `seed`, so a run can be repeated.
pub struct Lossy<S> {
    inner: S,
    latency: Duration,
    jitter: Duration,
    loss: f32,
    rng: u64,
    held: Vec<(Instant, Held)>,
}

/// A packet waiting to be sent: the message and where to.
struct Held {
    msg: Message,
    to: Box<dyn std::any::Any>,
}

impl<S> Lossy<S> {
    /// Wraps `inner`. `loss` is a fraction (0.02 = 2%).
    pub fn new(inner: S, latency: Duration, jitter: Duration, loss: f32, seed: u64) -> Lossy<S> {
        Lossy {
            inner,
            latency,
            jitter,
            loss,
            // xorshift must not start at zero.
            rng: (seed ^ 0x9E37_79B9_7F4A_7C15) | 1,
            held: Vec::new(),
        }
    }

    /// The wrapped socket.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    /// The wrapped socket, mutably.
    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    /// Next number from xorshift64*.
    fn next(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A uniform number in [0, 1).
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl<S> Lossy<S> {
    /// Sends every held packet that is due.
    fn flush<A>(&mut self)
    where
        S: NonBlockingSocket<A>,
        A: Clone + PartialEq + Eq + std::hash::Hash + 'static,
    {
        let now = Instant::now();
        let mut i = 0;
        while i < self.held.len() {
            if self.held[i].0 <= now {
                let (_, h) = self.held.swap_remove(i);
                if let Some(to) = h.to.downcast_ref::<A>() {
                    self.inner.send_to(&h.msg, to);
                }
            } else {
                i += 1;
            }
        }
    }
}

impl<S, A> NonBlockingSocket<A> for Lossy<S>
where
    S: NonBlockingSocket<A>,
    A: Clone + PartialEq + Eq + std::hash::Hash + 'static,
{
    fn send_to(&mut self, msg: &Message, addr: &A) {
        self.flush::<A>();
        if self.unit() < self.loss as f64 {
            return;
        }
        let jitter = self.jitter.mul_f64(self.unit());
        let due = Instant::now() + self.latency + jitter;
        self.held.push((
            due,
            Held {
                msg: msg.clone(),
                to: Box::new(addr.clone()),
            },
        ));
    }

    fn receive_all_messages(&mut self) -> Vec<(A, Message)> {
        self.flush::<A>();
        self.inner.receive_all_messages()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Records what is sent; never receives.
    struct Recorder(Arc<Mutex<Vec<(u32, Instant)>>>);

    impl NonBlockingSocket<u32> for Recorder {
        fn send_to(&mut self, _msg: &Message, addr: &u32) {
            self.0.lock().unwrap().push((*addr, Instant::now()));
        }
        fn receive_all_messages(&mut self) -> Vec<(u32, Message)> {
            Vec::new()
        }
    }

    /// Any valid message: GGRS's KeepAlive, built from its bincode bytes
    /// (magic u16, then body variant 7).
    fn keep_alive() -> Message {
        bincode::deserialize(&[0x34, 0x12, 7, 0, 0, 0]).expect("KeepAlive bytes")
    }

    fn run(seed: u64, loss: f32) -> (usize, Vec<u32>, Duration) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut s = Lossy::new(
            Recorder(log.clone()),
            Duration::from_millis(30),
            Duration::from_millis(10),
            loss,
            seed,
        );
        let start = Instant::now();
        let msg = keep_alive();
        for i in 0..400u32 {
            s.send_to(&msg, &i);
        }
        assert!(
            log.lock().unwrap().is_empty(),
            "nothing goes out before the latency"
        );
        while start.elapsed() < Duration::from_millis(80) {
            s.receive_all_messages();
            std::thread::sleep(Duration::from_millis(1));
        }
        let log = log.lock().unwrap();
        let earliest = log
            .iter()
            .map(|(_, t)| t.duration_since(start))
            .min()
            .unwrap();
        (log.len(), log.iter().map(|(a, _)| *a).collect(), earliest)
    }

    #[test]
    fn delays_and_drops_deterministically() {
        let (n, order_a, earliest) = run(42, 0.25);
        assert!(
            (250..=350).contains(&n),
            "{n} of 400 got through at 25% loss"
        );
        assert!(earliest >= Duration::from_millis(30), "{earliest:?}");
        let (n2, _, _) = run(42, 0.25);
        assert_eq!(n, n2, "same seed, same losses");
        let (none_lost, _, _) = run(7, 0.0);
        assert_eq!(none_lost, 400);
        // Jitter reorders some packets.
        let mut sorted = order_a.clone();
        sorted.sort();
        assert_ne!(order_a, sorted);
    }
}
