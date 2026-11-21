//! Input scripts: which buttons are held on which frames, and the named
//! frames where a session is checked.
//!
//! One item per line, `#` starts a comment:
//! - `<from>-<to> p<1..4> <BUTTON>...` holds buttons on frames from..=to:
//!   `A B Z START L R DU DD DL DR CU CD CL CR`, the stick as `X<n>` / `Y<n>`
//!   (-80..=80).
//! - `checkpoint <frame> <name>` names a frame to check after it runs.
//! - `end <frame>` is the session's length.
//!
//! Ports a script names are plugged in; port 1 always is.

use n64types::PadState;

#[derive(Debug, Clone)]
struct Hold {
    from: u64,
    to: u64,
    port: usize,
    buttons: u16,
    x: Option<i8>,
    y: Option<i8>,
}

#[derive(Debug, Clone)]
pub struct Script {
    holds: Vec<Hold>,
    checkpoints: Vec<(u64, String)>,
    end: u64,
    ports: [bool; 4],
}

fn button(name: &str) -> Option<u16> {
    Some(match name {
        "A" => 0x8000,
        "B" => 0x4000,
        "Z" => 0x2000,
        "START" => 0x1000,
        "DU" => 0x0800,
        "DD" => 0x0400,
        "DL" => 0x0200,
        "DR" => 0x0100,
        "L" => 0x0020,
        "R" => 0x0010,
        "CU" => 0x0008,
        "CD" => 0x0004,
        "CL" => 0x0002,
        "CR" => 0x0001,
        _ => return None,
    })
}

fn stick(v: &str) -> Option<i8> {
    v.parse::<i8>().ok().filter(|n| (-80..=80).contains(n))
}

impl Script {
    pub fn parse(text: &str) -> Result<Script, String> {
        let mut s = Script { holds: Vec::new(), checkpoints: Vec::new(), end: 0, ports: [true, false, false, false] };
        let mut end = None;
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = |why: &str| format!("line {}: {why}: {line}", n + 1);
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[0] {
                "end" => {
                    let [_, f] = words[..] else { return Err(bad("want: end <frame>")) };
                    end = Some(f.parse::<u64>().map_err(|_| bad("not a frame number"))?);
                }
                "checkpoint" => {
                    let [_, f, name] = words[..] else { return Err(bad("want: checkpoint <frame> <name>")) };
                    let f = f.parse::<u64>().map_err(|_| bad("not a frame number"))?;
                    s.checkpoints.push((f, name.to_string()));
                }
                range => {
                    let (from, to) = range.split_once('-').ok_or_else(|| bad("want: <from>-<to> p<n> BUTTONS"))?;
                    let from = from.parse::<u64>().map_err(|_| bad("not a frame number"))?;
                    let to = to.parse::<u64>().map_err(|_| bad("not a frame number"))?;
                    if to < from {
                        return Err(bad("the hold ends before it starts"));
                    }
                    let port = words
                        .get(1)
                        .and_then(|p| p.strip_prefix('p'))
                        .and_then(|p| p.parse::<usize>().ok())
                        .filter(|p| (1..=4).contains(p))
                        .ok_or_else(|| bad("want a port p1 to p4"))?
                        - 1;
                    let mut h = Hold { from, to, port, buttons: 0, x: None, y: None };
                    for w in &words[2..] {
                        if let Some(b) = button(w) {
                            h.buttons |= b;
                        } else if let Some(v) = w.strip_prefix('X') {
                            h.x = Some(stick(v).ok_or_else(|| bad(&format!("stick {w} is not -80..80")))?);
                        } else if let Some(v) = w.strip_prefix('Y') {
                            h.y = Some(stick(v).ok_or_else(|| bad(&format!("stick {w} is not -80..80")))?);
                        } else {
                            return Err(bad(&format!("unknown button {w}")));
                        }
                    }
                    s.ports[port] = true;
                    s.holds.push(h);
                }
            }
        }
        s.end = end.ok_or("the script has no `end <frame>` line")?;
        s.checkpoints.sort_by_key(|c| c.0);
        Ok(s)
    }

    /// The pads on `frame`.
    pub fn pads(&self, frame: u64) -> [PadState; 4] {
        let mut pads = [PadState::default(); 4];
        for h in self.holds.iter().filter(|h| (h.from..=h.to).contains(&frame)) {
            let p = &mut pads[h.port];
            p.buttons |= h.buttons;
            if let Some(x) = h.x {
                p.x = x;
            }
            if let Some(y) = h.y {
                p.y = y;
            }
        }
        pads
    }

    pub fn checkpoints(&self) -> &[(u64, String)] {
        &self.checkpoints
    }

    pub fn length(&self) -> u64 {
        self.end
    }

    /// Which ports have a controller plugged in.
    pub fn ports(&self) -> [bool; 4] {
        self.ports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_holds_checkpoints_and_end() {
        let s = Script::parse(
            "# a comment\n\
             10-12 p1 START\n\
             20-20 p2 A DL X-40 Y80\n\
             checkpoint 15 title\n\
             end 30\n",
        )
        .unwrap();
        assert_eq!(s.length(), 30);
        assert_eq!(s.checkpoints(), &[(15, "title".to_string())]);
        assert_eq!(s.pads(9)[0].buttons, 0);
        assert_eq!(s.pads(10)[0].buttons, 0x1000);
        assert_eq!(s.pads(12)[0].buttons, 0x1000);
        assert_eq!(s.pads(13)[0].buttons, 0);
        let p2 = s.pads(20)[1];
        assert_eq!((p2.buttons, p2.x, p2.y), (0x8000 | 0x0200, -40, 80));
        assert_eq!(s.ports(), [true, true, false, false]);
    }

    #[test]
    fn overlapping_holds_combine() {
        let s = Script::parse("0-10 p1 A\n5-15 p1 B R\nend 20\n").unwrap();
        assert_eq!(s.pads(3)[0].buttons, 0x8000);
        assert_eq!(s.pads(7)[0].buttons, 0x8000 | 0x4000 | 0x0010);
        assert_eq!(s.pads(12)[0].buttons, 0x4000 | 0x0010);
    }

    #[test]
    fn bad_line_names_its_number() {
        let e = Script::parse("10-5 p1 A\n").unwrap_err();
        assert!(e.contains("line 1"), "{e}");
        let e = Script::parse("end 9\n0-1 p1 JUMP\n").unwrap_err();
        assert!(e.contains("line 2") && e.contains("JUMP"), "{e}");
        let e = Script::parse("0-1 p5 A\n").unwrap_err();
        assert!(e.contains("line 1"), "{e}");
        let e = Script::parse("0-1 p1 X99\n").unwrap_err();
        assert!(e.contains("line 1"), "{e}");
    }

    #[test]
    fn a_script_needs_an_end() {
        assert!(Script::parse("0-1 p1 A\n").unwrap_err().contains("end"));
    }
}
