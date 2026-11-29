//! The Esc menu: video, audio, controls and text settings, drawn with egui
//! over the paused game. It edits a copy of the settings and hands back
//! every change at once, for the window to apply and save.

use crate::controls::{Control, Input};
use crate::settings::{Aspect, Filter, Scale, Settings, WindowMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Main,
    Video,
    Audio,
    Controls,
    Text,
    Game,
    Online,
}

#[derive(Debug, Clone)]
pub enum MenuAction {
    Resume,
    Changed(Settings),
    Quit,
    /// Online: host a match.
    Host,
    /// Online: join with this code.
    Join(String),
    /// Online: the same two players again.
    Rematch,
    /// Online: leave (or cancel) and play offline.
    LeaveOnline,
    /// Online, hosting: the joiner's reply code.
    Reply(String),
    /// Join the Players list (opening the Online page does).
    EnterLobby,
    /// Leave the Players list.
    LeaveLobby,
    /// This player's name in the list.
    SetName(String),
    /// Challenge the player with this key.
    Challenge(String),
    /// Withdraw this player's challenge.
    CancelChallenge,
    /// Accept or decline the challenge with this id.
    Accept(String),
    Decline(String),
    /// Never show the player with this key again.
    Hide(String),
}

pub struct Menu {
    pub open: bool,
    page: Page,
    /// The player and control waiting for its next key or button.
    waiting_for: Option<(usize, Control)>,
    /// The last thing the menu has to say (a replaced binding, a refusal).
    notice: Option<String>,
    /// What loading the settings file had to say, shown until first closed.
    load_notices: Vec<String>,
    /// The player the controls page shows.
    player: usize,
    /// The connected gamepads: gilrs id and name.
    gamepads: Vec<(usize, String)>,
    /// What the Online page shows.
    online: crate::lobby::View,
    /// The join code being typed or pasted.
    join_text: String,
    /// The joiner's reply code, pasted by the host.
    reply_text: String,
    /// The name being typed for the Players list.
    name_text: String,
    /// Put the keyboard / controller focus on the page's first item on the
    /// next frame (the menu just opened or changed page).
    focus_first: bool,
    /// What each player's controller sends the game now, and from what.
    live: [String; 2],
}

impl Menu {
    pub fn new(load_notices: Vec<String>) -> Menu {
        Menu { open: false, page: Page::Main, waiting_for: None, notice: None, load_notices, player: 0, gamepads: Vec::new(), live: Default::default(), online: crate::lobby::View::Off, join_text: String::new(), reply_text: String::new(), name_text: String::new(), focus_first: false }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn waiting_for(&self) -> Option<(usize, Control)> {
        self.waiting_for
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The gamepads connected now, by gilrs id and name, for the controls page.
    pub fn set_gamepads(&mut self, pads: Vec<(usize, String)>) {
        self.gamepads = pads;
    }

    /// What each player's controller sends the game now (see
    /// `controls::live_input`), shown on the controls page.
    pub fn set_live(&mut self, live: [String; 2]) {
        self.live = live;
    }

    /// The online lobby's state, for the Online page.
    pub fn set_online(&mut self, v: crate::lobby::View) {
        self.online = v;
    }

    /// One page back (B on a controller); false on the main page.
    pub fn back(&mut self) -> bool {
        if self.page == Page::Main {
            return false;
        }
        self.page = Page::Main;
        self.waiting_for = None;
        self.focus_first = true;
        true
    }

    /// Opens the menu on the Online page (a session just ended).
    pub fn show_online(&mut self) {
        self.open = true;
        self.page = Page::Online;
        self.waiting_for = None;
    }

    /// Shows a message under the menu (a save that failed, say).
    pub fn say(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    /// Opens on the main page, or closes, forgetting any wait.
    pub fn toggle(&mut self) {
        self.focus_first = true;
        self.open = !self.open;
        self.page = Page::Main;
        self.waiting_for = None;
        if !self.open {
            self.load_notices.clear();
            self.notice = None;
        }
    }

    /// The next key or button after a binding was clicked. Esc cancels
    /// (and is never bound); anything else is bound, saying what it replaced.
    pub fn capture(&mut self, input: Input, settings: &mut Settings) -> Option<MenuAction> {
        let (player, control) = self.waiting_for.take()?;
        let notice = settings.controls.bind(player, control, input.clone());
        let refused = input == Input::Key(crate::controls::MENU_KEY.into());
        self.notice = notice;
        (!refused).then(|| MenuAction::Changed(settings.clone()))
    }

    /// Draws the menu; returns what the player did this frame.
    pub fn ui(&mut self, ctx: &egui::Context, settings: &Settings) -> Option<MenuAction> {
        if !self.open {
            return None;
        }
        let mut s = settings.clone();
        let mut action = None;
        egui::Area::new(egui::Id::new("dim")).order(egui::Order::Background).interactable(false).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
            ui.painter().rect_filled(ctx.screen_rect(), 0.0, egui::Color32::from_black_alpha(150));
        });
        egui::Window::new("Clay Fighter: Sculptor's Cut")
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(360.0);
                if let Some(n) = &self.notice {
                    ui.colored_label(egui::Color32::from_rgb(255, 210, 90), n.as_str());
                    ui.separator();
                }
                match self.page {
                    Page::Main => action = self.main(ui),
                    Page::Video => self.video(ui, &mut s.video),
                    Page::Audio => {
                        ui.add(egui::Slider::new(&mut s.audio.volume, 0..=100).text("Volume"));
                    }
                    Page::Controls => self.controls(ui, &mut s.controls),
                    Page::Game => {
                        ui.checkbox(&mut s.game.unlock_all, "All characters from the start");
                        ui.label("At character select, put the cursor on a \"?\" box and press R to pick a secret fighter.");
                        ui.add_space(8.0);
                        ui.checkbox(&mut s.game.move_lists, "Move lists in the side bars");
                        ui.label("In a fight, each fighter's moves fill the black bar on its player's side (16:9: over the picture's sides; 4:3: in the black bars of a window wider than the picture).");
                    }
                    Page::Online => action = self.online_page(ui, &mut s),
                    Page::Text => {
                        ui.checkbox(&mut s.text.replace, "Sharp text");
                        ui.label("Redraws the game's lettering from a vector font at full resolution.");
                    }
                }
                if self.page != Page::Main {
                    ui.separator();
                    let back = ui.button("Back");
                    if self.focus_first {
                        back.request_focus();
                        self.focus_first = false;
                    }
                    if back.clicked() {
                        self.page = Page::Main;
                        self.waiting_for = None;
                    }
                }
                if !self.load_notices.is_empty() {
                    ui.separator();
                    ui.label("The settings file had problems:");
                    for n in &self.load_notices {
                        ui.small(n.as_str());
                    }
                }
            });
        if action.is_none() && s != *settings {
            action = Some(MenuAction::Changed(s));
        }
        action
    }

    fn main(&mut self, ui: &mut egui::Ui) -> Option<MenuAction> {
        let mut action = None;
        ui.vertical_centered_justified(|ui| {
            let resume = ui.button("Resume");
            if self.focus_first {
                resume.request_focus();
                self.focus_first = false;
            }
            if resume.clicked() {
                action = Some(MenuAction::Resume);
            }
            if matches!(self.online, crate::lobby::View::Playing { .. }) {
                ui.label("Online: the match keeps running while this menu is open.");
            }
            if ui.button("Online").clicked() {
                self.page = Page::Online;
                self.notice = None;
                self.focus_first = true;
                action = Some(MenuAction::EnterLobby);
            }
            for (label, page) in [("Video", Page::Video), ("Audio", Page::Audio), ("Controls", Page::Controls), ("Text", Page::Text), ("Game", Page::Game)] {
                if ui.button(label).clicked() {
                    self.page = page;
                    self.focus_first = true;
                    self.notice = None;
                }
            }
            if ui.button("Quit").clicked() {
                action = Some(MenuAction::Quit);
            }
        });
        action
    }

    /// Hosting or joining with a code, and the online settings.
    fn code_page(&mut self, ui: &mut egui::Ui, s: &mut Settings) -> Option<MenuAction> {
        let mut action = None;
        ui.label("Play someone over the internet. One player hosts and sends the code (in Discord, say); the other pastes it here. The host is player 1. The game restarts from the beginning for both.");
        ui.add_space(6.0);
        if ui.button("Host a match").clicked() {
            action = Some(MenuAction::Host);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.join_text).hint_text("Paste the join code").desired_width(300.0));
            if ui.button("Join").clicked() {
                action = Some(MenuAction::Join(self.join_text.trim().to_string()));
            }
        });
        ui.add_space(6.0);
        ui.checkbox(&mut s.online.auto_delay, "Choose the input delay from the ping (recommended)");
        ui.add_enabled(!s.online.auto_delay, egui::Slider::new(&mut s.online.input_delay, 0..=4).text("Input delay (frames)"));
        ui.small("More delay hides more lag; less feels quicker. Each player picks their own.");
        ui.small("Online you play with Player 1's controls (Controls page), whichever side you are.");
        action
    }

    /// The Players list: name, challenges to answer, this player's
    /// challenge, and everyone online.
    #[allow(clippy::too_many_arguments)]
    fn players_page(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        players: &[netplay::nostr::Player],
        incoming: &[(String, netplay::nostr::Player, u64)],
        outgoing: Option<&(netplay::nostr::Player, u64)>,
        relays: usize,
        note: Option<&str>,
    ) -> Option<MenuAction> {
        use netplay::nostr::Status;
        let mut action = None;
        let gold = egui::Color32::from_rgb(255, 210, 90);
        if name == "player" || name.is_empty() {
            ui.label("Choose a name for the player list (3 to 16 characters):");
        } else {
            ui.label(format!("You are {name} in the player list."));
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.name_text).hint_text("Your name").desired_width(200.0).char_limit(16));
            if ui.button("Use this name").clicked() {
                action = Some(MenuAction::SetName(self.name_text.trim().to_string()));
            }
        });
        if relays == 0 {
            ui.colored_label(gold, "Reaching the player list... (if this stays, the lobby servers cannot be reached; playing with a code below still works)");
        }
        if let Some(n) = note {
            ui.colored_label(gold, n);
        }
        for (id, from, left) in incoming {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(format!("{} {} challenges you ({left}s)", from.name, from.tag)).color(gold));
            ui.horizontal(|ui| {
                if ui.button("Accept").clicked() {
                    action = Some(MenuAction::Accept(id.clone()));
                }
                if ui.button("Decline").clicked() {
                    action = Some(MenuAction::Decline(id.clone()));
                }
            });
            ui.small("Accepting restarts your game for the match. They will be player 1 (left), you player 2 (right).");
        }
        if let Some((to, left)) = outgoing {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(format!("Waiting for {} {} to answer ({left}s)...", to.name, to.tag));
                if ui.button("Cancel").clicked() {
                    action = Some(MenuAction::CancelChallenge);
                }
            });
        }
        ui.add_space(6.0);
        if players.is_empty() {
            ui.label("Nobody else is in the list right now.");
        }
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            egui::Grid::new("players").num_columns(4).spacing([12.0, 4.0]).show(ui, |ui| {
                for p in players {
                    ui.label(format!("{} {}", p.name, p.tag));
                    ui.label(p.status.as_str());
                    if p.status == Status::Available && outgoing.is_none() {
                        if ui.button("Challenge").clicked() {
                            action = Some(MenuAction::Challenge(p.key.clone()));
                        }
                    } else {
                        ui.label("");
                    }
                    if ui.small_button("Hide").clicked() {
                        action = Some(MenuAction::Hide(p.key.clone()));
                    }
                    ui.end_row();
                }
            });
        });
        ui.small("You challenge as player 1 (left); whoever you challenge plays player 2 (right). Every match uses rollback netcode.");
        ui.small("Your name and status are public. The lobby servers see your internet address, as any website does; other players get it only when you play them.");
        action
    }

    fn online_page(&mut self, ui: &mut egui::Ui, s: &mut Settings) -> Option<MenuAction> {
        use crate::lobby::View;
        let mut action = None;
        let gold = egui::Color32::from_rgb(255, 210, 90);
        match self.online.clone() {
            View::Off => {
                action = self.code_page(ui, s);
                ui.add_space(6.0);
                if ui.button("Show the player list").clicked() {
                    action = Some(MenuAction::EnterLobby);
                }
            }
            View::Preparing => {
                ui.label("Finding your address on the internet...");
                if ui.button("Cancel").clicked() {
                    action = Some(MenuAction::LeaveOnline);
                }
            }
            View::Hosting { code, note, status } => {
                ui.label("Send this code to the other player:");
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&code).monospace().size(18.0).color(gold));
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(code.clone());
                    }
                });
                if let Some(n) = note {
                    ui.small(n);
                }
                ui.label(status);
                ui.add_space(6.0);
                ui.small("Not connecting after a few seconds? Ask the other player for the reply code their game shows, and paste it here:");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.reply_text).hint_text("Paste the reply code").desired_width(300.0));
                    if ui.button("Use").clicked() {
                        action = Some(MenuAction::Reply(self.reply_text.trim().to_string()));
                    }
                });
                if ui.button("Cancel").clicked() {
                    action = Some(MenuAction::LeaveOnline);
                }
            }
            View::Joining { status, reply } => {
                ui.label(status);
                if let Some(r) = reply {
                    ui.add_space(6.0);
                    ui.small("If it does not connect within a few seconds, send this reply code to the host:");
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&r).monospace().size(18.0).color(gold));
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(r.clone());
                        }
                    });
                }
                if ui.button("Cancel").clicked() {
                    action = Some(MenuAction::LeaveOnline);
                }
            }
            View::Playing { role, ping } => {
                let me = match role {
                    crate::online::Role::Host => "player 1",
                    crate::online::Role::Join => "player 2",
                };
                let ping = ping.map(|p| format!(", ping {p} ms")).unwrap_or_default();
                ui.label(egui::RichText::new(format!("Online as {me}{ping}")).color(gold));
                ui.label("Nobody can pause an online match: it keeps running while this menu is open, and your controller does nothing until you close it.");
                if ui.button("Leave match").clicked() {
                    action = Some(MenuAction::LeaveOnline);
                }
            }
            View::Ended { message, can_rematch } => {
                ui.label(message);
                ui.horizontal(|ui| {
                    if can_rematch && ui.button("Rematch").clicked() {
                        action = Some(MenuAction::Rematch);
                    }
                    if ui.button("Play offline").clicked() {
                        action = Some(MenuAction::LeaveOnline);
                    }
                });
                if can_rematch {
                    ui.small("Rematch reconnects with the same code; the other player presses Rematch too.");
                }
            }
            View::Players { name, players, incoming, outgoing, relays, note, connecting } => {
                action = self.players_page(ui, &name, &players, &incoming, outgoing.as_ref(), relays, note.as_deref());
                if connecting && ui.button("Cancel").clicked() {
                    action = Some(MenuAction::CancelChallenge);
                }
                ui.add_space(8.0);
                ui.separator();
                if outgoing.is_none() && !connecting {
                    egui::CollapsingHeader::new("Play a friend with a code").show(ui, |ui| {
                        if let Some(a) = self.code_page(ui, s) {
                            action = Some(a);
                        }
                    });
                }
                if ui.small_button("Leave the player list").clicked() {
                    action = Some(MenuAction::LeaveLobby);
                }
            }
            View::Failed { message } => {
                ui.colored_label(gold, message);
                if ui.button("OK").clicked() {
                    action = Some(MenuAction::LeaveOnline);
                }
            }
        }
        action
    }

    fn video(&mut self, ui: &mut egui::Ui, v: &mut crate::settings::Video) {
        egui::Grid::new("video").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Resolution");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    for k in 1..=8 {
                        ui.selectable_value(&mut v.scale, Scale::Fixed(k), format!("{k}x"));
                    }
                });
                ui.selectable_value(&mut v.scale, Scale::MatchWindow, "Match window");
            });
            ui.end_row();
            ui.label("Picture");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut v.aspect, Aspect::Wide, "16:9");
                ui.selectable_value(&mut v.aspect, Aspect::Bars, "4:3");
                ui.selectable_value(&mut v.aspect, Aspect::Stretch, "Stretch");
            });
            ui.end_row();
            ui.label("Filtering");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut v.filter, Filter::Game, "As the game");
                ui.selectable_value(&mut v.filter, Filter::Sharp, "Sharp");
                ui.selectable_value(&mut v.filter, Filter::Smooth, "Smooth");
            });
            ui.end_row();
            ui.label("Window");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut v.window, WindowMode::Windowed, "Windowed");
                ui.selectable_value(&mut v.window, WindowMode::Borderless, "Borderless");
                ui.selectable_value(&mut v.window, WindowMode::Fullscreen, "Fullscreen");
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut v.vsync, "VSync");
            ui.end_row();
        });
    }

    fn controls(&mut self, ui: &mut egui::Ui, c: &mut crate::controls::Controls) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.player, 0, "Player 1");
            ui.selectable_value(&mut self.player, 1, "Player 2");
        });
        let p = self.player;
        ui.checkbox(&mut c.players[p].keyboard, "Keyboard");
        ui.horizontal_wrapped(|ui| {
            ui.label("Gamepad");
            ui.selectable_value(&mut c.players[p].pad, None, "None");
            for (id, name) in &self.gamepads {
                let twin = self.gamepads.iter().filter(|(_, n)| n == name).count() > 1;
                let label = if twin { format!("{name} ({})", id + 1) } else { name.clone() };
                ui.selectable_value(&mut c.players[p].pad, Some(*id), label);
            }
            if let Some(id) = c.players[p].pad.filter(|id| !self.gamepads.iter().any(|(g, _)| g == id)) {
                ui.label(format!("gamepad {} (not connected)", id + 1));
            }
        });
        ui.add(egui::Slider::new(&mut c.deadzone, 0..=90).text("Stick dead zone %"));
        ui.small("With a controller: Back / View (or the guide button) opens this menu, the d-pad moves, A chooses, B goes back. A pad whose layout is unknown still works: bind its buttons here by number.");
        ui.label(&self.live[p]);
        egui::Grid::new("bindings").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            for control in Control::ALL {
                ui.label(control.label());
                let text = if self.waiting_for == Some((p, control)) {
                    "Press a key or button...".to_string()
                } else {
                    let names: Vec<String> = c.inputs(p, control).iter().map(|i| i.label()).collect();
                    if names.is_empty() {
                        "(none)".to_string()
                    } else {
                        names.join(", ")
                    }
                };
                if ui.button(text).clicked() {
                    self.waiting_for = Some((p, control));
                    self.notice = None;
                }
                ui.end_row();
            }
        });
    }
}
