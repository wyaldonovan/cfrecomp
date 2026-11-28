//! Move lists for the side bars: every fighter's moves (`moves.toml`), the
//! fighter each player has in a fight (read from the game's RAM), inputs
//! drawn as arrows and this player's own buttons, and a layout that fits a
//! bar without spilling.

use crate::controls::{Control, Controls, Input};
use serde::Deserialize;
use std::sync::OnceLock;

/// Where the game keeps each player's fighter number in a fight, in arcade
/// and VS mode alike (an earlier copy at 0x0D6543 is right in arcade only:
/// in VS it stays 0, Frosty, whoever was picked).
pub const FIGHTER_ADDR: [usize; 2] = [0x0DCA8B, 0x0DCA93];

/// The record holding the fighter numbers starts with a code address the
/// game writes once the fighters are loaded; zero before (the numbers read
/// 0, Frosty, then).
pub const FIGHTERS_READY: usize = 0x0DCA80;

/// The game keeps the code address of the scene it is running here: the
/// combat scene's from the arena's introduction to the win screen, another
/// at the menus and character select. (The fighter numbers stay set after a
/// match, back at character select, so they alone cannot say a fight is on.)
pub const SCENE_ADDR: usize = 0x0AA658;
pub const COMBAT_SCENE: u32 = 0x8018_1D60;

/// Whether the combat scene is running (arena intro, rounds, win screen).
pub fn in_combat(rdram: &[u8]) -> bool {
    rdram.get(SCENE_ADDR..SCENE_ADDR + 4).is_some_and(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) == COMBAT_SCENE)
}

/// The fighter numbers in a fight now, or `None` for a player with none
/// (and for both outside the combat scene).
pub fn fighters_now(rdram: &[u8]) -> [Option<u8>; 2] {
    let ready = in_combat(rdram) && rdram.get(FIGHTERS_READY..FIGHTERS_READY + 4).is_some_and(|w| w.iter().any(|&x| x != 0));
    FIGHTER_ADDR.map(|a| rdram.get(a).copied().filter(|id| ready && fighter(*id).is_some()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub name: String,
    pub input: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Fighter {
    pub id: u8,
    pub name: String,
    pub special: Vec<Move>,
    pub supers: Vec<Move>,
    pub claytality: Vec<Move>,
    pub other: Vec<Move>,
}

impl Fighter {
    /// The sections in the order the bars show them.
    pub fn sections(&self) -> [(&'static str, &[Move]); 4] {
        [("Special", &self.special), ("Super", &self.supers), ("Claytality", &self.claytality), ("Throws & taunts", &self.other)]
    }
}

#[derive(Deserialize)]
struct File {
    fighter: Vec<Raw>,
}

#[derive(Deserialize)]
struct Raw {
    id: u8,
    name: String,
    special: Vec<Vec<String>>,
    #[serde(rename = "super")]
    supers: Vec<Vec<String>>,
    claytality: Vec<Vec<String>>,
    other: Vec<Vec<String>>,
}

fn moves(raw: Vec<Vec<String>>) -> Vec<Move> {
    raw.into_iter()
        .map(|m| {
            let mut it = m.into_iter();
            Move { name: it.next().unwrap_or_default(), input: it.next().unwrap_or_default(), note: it.next() }
        })
        .collect()
}

fn all() -> &'static [Fighter] {
    static ALL: OnceLock<Vec<Fighter>> = OnceLock::new();
    ALL.get_or_init(|| {
        let file: File = toml::from_str(include_str!("moves.toml")).expect("moves.toml reads");
        file.fighter
            .into_iter()
            .map(|r| Fighter {
                id: r.id,
                name: r.name,
                special: moves(r.special),
                supers: moves(r.supers),
                claytality: moves(r.claytality),
                other: moves(r.other),
            })
            .collect()
    })
}

/// The list for fighter number `id`.
pub fn fighter(id: u8) -> Option<&'static Fighter> {
    all().iter().find(|f| f.id == id)
}

/// The game's button names in the data, the control each is, and its N64 name.
const BUTTONS: [(&str, Control, &str); 9] = [
    ("WP", Control::B, "B"),
    ("FP", Control::CLeft, "C◀"),
    ("BP", Control::CUp, "C▲"),
    ("WK", Control::A, "A"),
    ("FK", Control::CDown, "C▼"),
    ("BK", Control::CRight, "C▶"),
    ("L", Control::L, "L"),
    ("R", Control::R, "R"),
    ("Z", Control::Z, "Z"),
];

/// What each of the game's buttons is called for one player.
#[derive(Debug, Clone)]
pub struct Buttons {
    labels: [String; 9],
}

fn pad_label(b: &str) -> String {
    match b {
        "South" => "A",
        "East" => "B",
        "West" => "X",
        "North" => "Y",
        "LeftTrigger" => "LB",
        "RightTrigger" => "RB",
        "LeftTrigger2" => "LT",
        "RightTrigger2" => "RT",
        "Select" => "Back",
        "LeftThumb" => "LS",
        "RightThumb" => "RS",
        "DPadUp" => "D↑",
        "DPadDown" => "D↓",
        "DPadLeft" => "D←",
        "DPadRight" => "D→",
        other => other,
    }
    .to_string()
}

fn key_label(k: &str) -> String {
    match k {
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        _ => Input::Key(k.into()).label(),
    }
}

impl Buttons {
    /// The N64's own names.
    pub fn n64() -> Buttons {
        Buttons { labels: BUTTONS.map(|(_, _, n)| n.to_string()) }
    }

    /// The buttons `player` presses: their gamepad's when `gamepad` (one is
    /// connected), else their keys. The right stick plays the C buttons
    /// when no gamepad button is bound to them.
    pub fn for_player(controls: &Controls, player: usize, gamepad: bool) -> Buttons {
        Buttons {
            labels: BUTTONS.map(|(_, control, n64)| {
                let inputs = controls.inputs(player, control);
                let pad = inputs.iter().find_map(|i| if let Input::Pad(b) = i { Some(pad_label(b)) } else { None });
                let key = inputs.iter().find_map(|i| if let Input::Key(k) = i { Some(key_label(k)) } else { None });
                let stick = match control {
                    Control::CUp => Some("RS↑"),
                    Control::CDown => Some("RS↓"),
                    Control::CLeft => Some("RS←"),
                    Control::CRight => Some("RS→"),
                    _ => None,
                };
                let found = if gamepad { pad.or(stick.map(String::from)) } else { key };
                found.unwrap_or_else(|| n64.to_string())
            }),
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        BUTTONS.iter().position(|(n, _, _)| *n == name).map(|i| self.labels[i].as_str())
    }

    /// The punch and kick buttons, weak to strong.
    pub fn key_lines(&self) -> [String; 2] {
        let l = &self.labels;
        [format!("Punch {} {} {}", l[0], l[1], l[2]), format!("Kick {} {} {}", l[3], l[4], l[5])]
    }

    pub fn key_line(&self) -> String {
        self.key_lines().join("   ")
    }
}

fn direction(d: &str) -> Option<&'static str> {
    Some(match d {
        "U" => "↑",
        "UF" => "↗",
        "F" => "→",
        "DF" => "↘",
        "D" => "↓",
        "DB" => "↙",
        "B" => "←",
        "UB" => "↖",
        _ => return None,
    })
}

fn atom(a: &str, b: &Buttons) -> Result<String, String> {
    if let Some(d) = direction(a) {
        return Ok(d.into());
    }
    if let Some(rest) = a.strip_prefix("hold-") {
        return Ok(format!("hold {}", atom(rest, b)?));
    }
    match a {
        "P" | "K" => Ok(a.into()),
        _ => b.get(a).map(String::from).ok_or_else(|| format!("unknown step '{a}'")),
    }
}

/// An input from the data, drawn: arrows for directions (→ toward the
/// opponent), this player's buttons for specific strengths.
pub fn render(input: &str, b: &Buttons) -> Result<String, String> {
    let mut out = String::new();
    let mut joinable = false;
    for tok in input.split_whitespace() {
        let (body, comma) = match tok.strip_suffix(',') {
            Some(body) => (body, true),
            None => (tok, false),
        };
        let parts: Result<Vec<String>, String> = body
            .split('+')
            .map(|p| p.split('/').map(|a| atom(a, b)).collect::<Result<Vec<_>, _>>().map(|v| v.join("/")))
            .collect();
        let text = parts?.join("+");
        let is_dir = direction(body).is_some();
        if !(out.is_empty() || (joinable && is_dir)) {
            out.push(' ');
        }
        out.push_str(&text);
        if comma {
            out.push(',');
        }
        joinable = is_dir && !comma;
    }
    if out.is_empty() {
        return Err("no input".into());
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Who plays this side (above the fighter's name).
    Who,
    Title,
    Key,
    Heading,
    Name,
    Input,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub kind: LineKind,
}

impl Line {
    /// The font size of this line at base size `base`.
    pub fn size(&self, base: f32) -> f32 {
        match self.kind {
            LineKind::Title => base * 1.3,
            LineKind::Who => base * 1.05,
            LineKind::Heading => base * 1.05,
            _ => base,
        }
    }

    /// The height this line takes, gaps included.
    pub fn height(&self, base: f32) -> f32 {
        let gap = match self.kind {
            LineKind::Heading => base * 0.6,
            LineKind::Name => base * 0.15,
            _ => 0.0,
        };
        self.size(base) * 1.2 + gap
    }
}

/// The sections as blocks of (kind, pieces): a line is its pieces joined
/// by spaces, and wraps between pieces when too wide.
fn blocks(f: &Fighter, b: &Buttons, who: &str) -> Vec<Vec<(LineKind, Vec<String>)>> {
    let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let [punch, kick] = b.key_lines();
    let mut header = Vec::new();
    if !who.is_empty() {
        header.push((LineKind::Who, words(who)));
    }
    let mut out = vec![header];
    out[0].extend([
        (LineKind::Title, words(&f.name)),
        (LineKind::Key, words(&punch)),
        (LineKind::Key, words(&kick)),
        (LineKind::Key, words("→ toward the opponent")),
    ]);
    for (heading, moves) in f.sections() {
        if moves.is_empty() {
            continue;
        }
        let mut block = vec![(LineKind::Heading, vec![heading.to_string()])];
        for m in moves {
            block.push((LineKind::Name, words(&m.name)));
            let input = render(&m.input, b).unwrap_or_else(|_| m.input.clone());
            // Wrap only after a comma, so a step is never split.
            let mut pieces: Vec<String> = Vec::new();
            for tok in input.split(' ') {
                match pieces.last_mut() {
                    Some(last) if !last.ends_with(',') => {
                        last.push(' ');
                        last.push_str(tok);
                    }
                    _ => pieces.push(tok.to_string()),
                }
            }
            if let Some(n) = &m.note {
                pieces.push(format!("({n})"));
            }
            block.push((LineKind::Input, pieces));
        }
        out.push(block);
    }
    out
}

/// Lays out `pieces` greedily within `w`; `None` when one piece alone is wider.
fn wrap(kind: LineKind, pieces: &[String], w: f32, base: f32, measure: &impl Fn(&str, f32) -> f32) -> Option<Vec<Line>> {
    let size = Line { text: String::new(), kind }.size(base);
    let mut lines: Vec<Line> = Vec::new();
    let mut cur = String::new();
    for p in pieces {
        let joined = if cur.is_empty() { p.clone() } else { format!("{cur} {p}") };
        if measure(&joined, size) <= w {
            cur = joined;
        } else {
            if measure(p, size) > w {
                return None;
            }
            lines.push(Line { text: std::mem::take(&mut cur), kind });
            cur = p.clone();
        }
    }
    if !cur.is_empty() {
        lines.push(Line { text: cur, kind });
    }
    Some(lines)
}

/// The largest base size, and the lines, that fit fighter `f`'s list in a
/// `w` by `h` bar, `measure` giving a text's width at a font size. When
/// even the smallest size cannot hold every section, whole sections are
/// left out from the end. `None` when not even the name and buttons fit.
pub fn fit(f: &Fighter, b: &Buttons, w: f32, h: f32, measure: impl Fn(&str, f32) -> f32) -> Option<(f32, Vec<Line>)> {
    fit_who(f, b, "", w, h, measure)
}

/// `fit`, headed by `who` plays this side (nothing when empty).
pub fn fit_who(f: &Fighter, b: &Buttons, who: &str, w: f32, h: f32, measure: impl Fn(&str, f32) -> f32) -> Option<(f32, Vec<Line>)> {
    const SIZES: std::ops::RangeInclusive<u32> = 9..=20;
    let blocks = blocks(f, b, who);
    for n in (1..=blocks.len()).rev() {
        'size: for base in SIZES.rev().map(|s| s as f32) {
            let mut lines = Vec::new();
            for (kind, pieces) in blocks[..n].iter().flatten() {
                match wrap(*kind, pieces, w, base, &measure) {
                    Some(l) => lines.extend(l),
                    None => continue 'size,
                }
            }
            if lines.iter().map(|l| l.height(base)).sum::<f32>() <= h {
                return Some((base, lines));
            }
        }
    }
    None
}

/// Adds the arrows and triangles the inputs use (Noto Sans Math, OFL)
/// behind egui's own fonts.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symbols".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../fonts/NotoSansMath-Regular.ttf"))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push("symbols".into());
    }
    // The bars: arrows all from one font so they match, letters from egui's.
    let mut bars: Vec<String> = vec!["symbols".into()];
    bars.extend(fonts.families[&egui::FontFamily::Proportional].iter().filter(|f| *f != "symbols").cloned());
    fonts.families.insert(egui::FontFamily::Name(BAR_FONT.into()), bars);
    ctx.set_fonts(fonts);
}

/// The font family the bars are written in.
const BAR_FONT: &str = "move lists";

fn bar_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name(BAR_FONT.into()))
}

/// The narrowest bar worth writing in, in pixels.
const MIN_BAR: u32 = 80;

/// The bars beside the picture in a window, as pixel rectangles (x, y,
/// width, height), left then right; `None` when there are none worth
/// writing in.
pub fn bars(window: (u32, u32), stretch: bool) -> Option<[(u32, u32, u32, u32); 2]> {
    let (x, _, vw, _) = render::viewport(window, stretch)?;
    if x < MIN_BAR {
        return None;
    }
    let (w, h) = window;
    Some([(0, 0, x, h), (x + vw, 0, w - x - vw, h)])
}

/// The move list panels over a 16:9 picture: the extra columns on each side
/// that `render::Aspect::Wide` adds to the game's 4:3 view (an eighth of the
/// picture each, as wide as the 4:3 bars at the same height), widened by any
/// black bars beyond the picture; `None` when too narrow to write in.
pub fn wide_panels(window: (u32, u32)) -> Option<[(u32, u32, u32, u32); 2]> {
    let (vx, vy, vw, vh) = render::viewport_for(window, false, render::Aspect::Wide)?;
    let band = vw / 8;
    if vx + band < MIN_BAR {
        return None;
    }
    let (w, _) = window;
    Some([(0, vy, vx + band, vh), (vx + vw - band, vy, w - (vx + vw - band), vh)])
}

/// Darkens a panel so a move list reads over the picture.
pub fn backing(ctx: &egui::Context, rect: egui::Rect) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("move lists")));
    painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(170));
}

/// The last layout of one bar, kept until its fighter, size or buttons change.
#[derive(Default)]
pub struct BarCache {
    key: Option<(u8, u32, u32, String, String)>,
    laid: Option<(f32, Vec<Line>)>,
}

/// Paints fighter `f`'s list in `rect` (egui points), behind any menu.
pub fn paint(ctx: &egui::Context, rect: egui::Rect, f: &Fighter, b: &Buttons, who: &str, cache: &mut BarCache) {
    use egui::{Align2, Color32};
    let pad = (rect.width() * 0.07).clamp(4.0, 24.0);
    let inner = rect.shrink(pad);
    let key = (f.id, inner.width() as u32, inner.height() as u32, b.key_line(), who.to_string());
    if cache.key.as_ref() != Some(&key) {
        let measure = |t: &str, size: f32| {
            ctx.fonts(|fonts| fonts.layout_no_wrap(t.to_string(), bar_font(size), Color32::WHITE).size().x)
        };
        cache.laid = fit_who(f, b, who, inner.width(), inner.height(), measure);
        cache.key = Some(key);
    }
    let Some((base, lines)) = &cache.laid else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("move lists")));
    let mut y = inner.top();
    for l in lines {
        let size = l.size(*base);
        y += l.height(*base) - size * 1.2;
        let color = match l.kind {
            LineKind::Title => Color32::from_rgb(255, 205, 80),
            LineKind::Who => Color32::WHITE,
            LineKind::Key => Color32::from_gray(150),
            LineKind::Heading => Color32::from_rgb(255, 140, 60),
            LineKind::Name => Color32::from_gray(235),
            LineKind::Input => Color32::from_rgb(140, 205, 255),
        };
        painter.text(egui::pos2(inner.left(), y), Align2::LEFT_TOP, &l.text, bar_font(size), color);
        y += size * 1.2;
    }
}
