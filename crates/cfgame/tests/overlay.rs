//! The Esc menu, driven headless: egui with synthetic input, no window.

use cfgame::controls::{Control, Input};
use cfgame::overlay::{Menu, MenuAction, Page};
use cfgame::settings::{Scale, Settings};

struct Harness {
    ctx: egui::Context,
    menu: Menu,
    settings: Settings,
    /// Where each text was drawn on the last frame.
    texts: Vec<(String, egui::Rect)>,
}

impl Harness {
    fn new() -> Harness {
        let mut menu = Menu::new(Vec::new());
        menu.open = true;
        Harness { ctx: egui::Context::default(), menu, settings: Settings::default(), texts: Vec::new() }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Option<MenuAction> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 720.0))),
            events,
            ..Default::default()
        };
        let mut action = None;
        let out = self.ctx.run(raw, |ctx| action = self.menu.ui(ctx, &self.settings));
        self.texts.clear();
        for clipped in &out.shapes {
            collect(&clipped.shape, &mut self.texts);
        }
        if let Some(MenuAction::Changed(s)) = &action {
            self.settings = s.clone();
        }
        action
    }

    fn has(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    /// Clicks the widget showing `text`; returns the action of the click.
    fn click(&mut self, text: &str) -> Option<MenuAction> {
        // A new egui window measures itself on its first frame, unseen.
        for _ in 0..3 {
            if self.has(text) {
                break;
            }
            self.frame(Vec::new());
        }
        let Some((_, r)) = self.texts.iter().find(|(t, _)| t == text) else {
            panic!("no {text:?} on screen: {:?}", self.texts.iter().map(|t| &t.0).collect::<Vec<_>>())
        };
        let pos = r.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        let a = self.frame(vec![button(false)]);
        let b = self.frame(Vec::new());
        a.or(b)
    }
}

fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
        _ => {}
    }
}

#[test]
fn esc_menu_lists_the_pages() {
    let mut h = Harness::new();
    h.frame(Vec::new());
    h.frame(Vec::new());
    for label in ["Resume", "Online", "Video", "Audio", "Controls", "Text", "Game", "Quit"] {
        assert!(h.has(label), "{label} missing from {:?}", h.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    }
    assert!(matches!(h.click("Resume"), Some(MenuAction::Resume)));
}

#[test]
fn changing_scale_emits_changed_settings() {
    let mut h = Harness::new();
    assert!(h.click("Video").is_none());
    assert_eq!(h.menu.page(), Page::Video);
    match h.click("4x") {
        Some(MenuAction::Changed(s)) => assert_eq!(s.video.scale, Scale::Fixed(4)),
        other => panic!("{other:?}"),
    }
    match h.click("Match window") {
        Some(MenuAction::Changed(s)) => assert_eq!(s.video.scale, Scale::MatchWindow),
        other => panic!("{other:?}"),
    }
    h.click("Back");
    assert_eq!(h.menu.page(), Page::Main);
}

#[test]
fn rebinding_waits_for_input_and_reports_replacement() {
    let mut h = Harness::new();
    h.click("Controls");
    assert_eq!(h.menu.page(), Page::Controls);
    // Player 1's A shows its key and button; clicking it waits for input.
    let a_label = h.texts.iter().find(|(t, _)| t.starts_with("K, ")).map(|t| t.0.clone()).expect("player 1 A's bindings");
    assert!(h.click(&a_label).is_none());
    assert_eq!(h.menu.waiting_for(), Some((0, Control::A)));
    // J is player 1's B: it moves to A, and the menu says so.
    let mut s = h.settings.clone();
    match h.menu.capture(Input::Key("KeyJ".into()), &mut s) {
        Some(MenuAction::Changed(n)) => assert_eq!(n.controls.inputs(0, Control::A)[1], &Input::Key("KeyJ".into())),
        other => panic!("{other:?}"),
    }
    assert_eq!(h.menu.waiting_for(), None);
    let notice = h.menu.notice().expect("a notice").to_string();
    assert!(notice.contains("J was player 1 B"), "{notice}");
    h.settings = s;
    h.frame(Vec::new());
    assert!(h.has(&notice), "the notice is on screen");
}

#[test]
fn capture_of_escape_is_refused() {
    let mut h = Harness::new();
    h.click("Controls");
    let a_label = h.texts.iter().find(|(t, _)| t.starts_with("K, ")).map(|t| t.0.clone()).unwrap();
    h.click(&a_label);
    let mut s = h.settings.clone();
    assert!(h.menu.capture(Input::Key("Escape".into()), &mut s).is_none());
    assert_eq!(s, Settings::default());
    assert_eq!(h.menu.notice(), Some("Esc always opens the menu"));
    assert_eq!(h.menu.waiting_for(), None, "Esc cancels the wait");
}

#[test]
fn load_notices_show_on_the_first_open() {
    let mut h = Harness::new();
    h.menu = Menu::new(vec!["video.scale = 99 is not a setting we understand; using the default".into()]);
    h.menu.open = true;
    h.frame(Vec::new());
    h.frame(Vec::new());
    assert!(h.texts.iter().any(|(t, _)| t.contains("video.scale")), "{:?}", h.texts);
}

#[test]
fn controls_page_names_the_connected_gamepads() {
    let mut h = Harness::new();
    h.menu.set_gamepads(vec![(0, "Wired Pad".into()), (5, "Wireless Pad".into())]);
    h.click("Controls");
    assert!(h.has("Wired Pad"), "{:?}", h.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    match h.click("Wireless Pad") {
        Some(MenuAction::Changed(s)) => assert_eq!(s.controls.players[0].pad, Some(5)),
        other => panic!("{other:?}"),
    }
    // Player 2's pad (id 1) is not connected, and says so.
    h.click("Player 2");
    assert!(h.texts.iter().any(|(t, _)| t.contains("not connected")), "{:?}", h.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
}

/// Online opens on the Players list (and joins it); each player shows with
/// their tag and status, a challenge to answer has Accept and Decline, and
/// clicking Challenge challenges that player.
#[test]
fn the_online_page_lists_players_and_challenges() {
    use netplay::nostr::{Player, Status};
    let mut h = Harness::new();
    assert!(matches!(h.click("Online"), Some(MenuAction::EnterLobby)));
    let player = |name: &str, key: &str, status| Player { key: key.into(), name: name.into(), tag: format!("#{}", &key[..4]), status };
    h.menu.set_online(cfgame::lobby::View::Players {
        name: "Alice".into(),
        players: vec![player("Bob", "3f2a0000", Status::Available), player("Carol", "c0c0aaaa", Status::InMatch)],
        incoming: vec![("id1".into(), player("Dan", "d4d4bbbb", Status::Busy), 25)],
        outgoing: None,
        relays: 2,
        note: None,
        connecting: false,
    });
    h.frame(Vec::new());
    h.frame(Vec::new());
    for t in ["Bob #3f2a", "Carol #c0c0", "in a match", "Accept", "Decline"] {
        assert!(h.has(t), "{t:?} missing: {:?}", h.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    }
    assert!(matches!(h.click("Challenge"), Some(MenuAction::Challenge(k)) if k == "3f2a0000"), "only Bob can be challenged");
    assert!(matches!(h.click("Accept"), Some(MenuAction::Accept(id)) if id == "id1"));
}

/// What a controller sends the menu (Tab to move, Space to choose, as the
/// window turns the d-pad and A into) works, starting on Resume: down to Online and choose it;
/// back (B) returns to the main page.
#[test]
fn the_menu_works_without_a_mouse() {
    let mut h = Harness::new();
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    let key = |key, shift: bool| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE },
    };
    // The menu opens with Resume highlighted: one step down is Online.
    h.menu.toggle();
    h.menu.toggle();
    h.frame(Vec::new());
    h.frame(vec![key(egui::Key::Tab, false)]);
    let a = h.frame(vec![key(egui::Key::Space, false)]);
    let a = a.or(h.frame(Vec::new()));
    assert!(matches!(a, Some(MenuAction::EnterLobby)), "{a:?}");
    assert_eq!(h.menu.page(), Page::Online);
    assert!(h.menu.back(), "B goes back a page");
    assert_eq!(h.menu.page(), Page::Main);
    assert!(!h.menu.back(), "on the main page B has nowhere to go back to");
}

