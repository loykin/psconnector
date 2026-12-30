//! The start screen while no PS5 is paired with this computer: sign in, turn the PS5 on, type the number it
//! shows. All three steps are listed, and the first one still to do is open. It goes on by itself.

use eframe::egui;

use super::{Action, Setup, no_console_advice, pin_form};
use crate::ui::theme::{self, Step};

/// Which steps are still to do: (sign in, turn on, type the number)
fn steps(signed_in: bool, on: bool) -> [Step; 3] {
    let after = |done: bool, open: bool| match (done, open) {
        (true, _) => Step::Done,
        (false, true) => Step::Now,
        (false, false) => Step::Later,
    };
    [after(signed_in, true), after(on, signed_in), after(false, signed_in && on)]
}

impl Setup {
    pub(super) fn first_pairing_steps(&mut self, ui: &mut egui::Ui, idle: bool, action: &mut Option<Action>) {
        let on: Vec<(String, String)> =
            self.consoles.iter().filter(|c| c.on).map(|c| (c.addr.clone(), c.name.clone())).collect();
        if self.pair.is_none()
            && let [(addr, _)] = &on[..]
        {
            self.pair = Some((addr.clone(), String::new()));
        }
        let signed_in = self.account.is_some() && self.login.is_none();
        let [sign_in, turn_on, number] = steps(signed_in, !on.is_empty());
        let about = "Three steps, needed once. The PS5 and this computer must be on the same network.";
        theme::card(ui, "Pair your PS5", Some(about), |ui| {
            ui.add_space(8.0);
            theme::step(ui, 1, "Sign in to PSN", sign_in, |ui| {
                if self.login.is_none() {
                    ui.label(theme::muted(ui, "Use the account you play with on the PS5."));
                }
                self.sign_in_form(ui, idle, action);
            });
            theme::step(ui, 2, "Turn the PS5 on", turn_on, |ui| self.turn_on(ui));
            theme::step(ui, 3, "Type the number the PS5 shows", number, |ui| self.number(ui, idle, &on, action));
        });
    }

    fn turn_on(&self, ui: &mut egui::Ui) {
        if let Some(c) = self.consoles.first() {
            let text = format!(
                "{} is in rest mode, and it can only be paired while it is on. Press its power button or the PS \
                 button on its controller. This goes on once it is on.",
                c.name
            );
            ui.label(theme::muted(ui, text));
        } else if self.searched {
            no_console_advice(
                ui,
                "No PS5 found yet. Check that it is on and on this network, or type its address below.",
                "",
            );
        } else {
            ui.label(theme::muted(ui, "Looking for it on this network…"));
        }
    }

    fn number(&mut self, ui: &mut egui::Ui, idle: bool, on: &[(String, String)], action: &mut Option<Action>) {
        let Some((addr, pin)) = &mut self.pair else {
            ui.label(theme::muted(ui, "Which PS5?"));
            for (addr, name) in on {
                if theme::secondary(ui, idle, &format!("{name} · {addr}")).clicked() {
                    let addr = addr.clone();
                    *action = Some(Box::new(move |s: &mut Setup| s.pair = Some((addr, String::new()))));
                }
            }
            return;
        };
        let name = on.iter().find(|(a, _)| a == addr).map_or(addr.as_str(), |(_, name)| name);
        ui.label(theme::muted(ui, format!("On {name}, as the same PSN account:")));
        ui.label("1. Open Settings → System → Remote Play.");
        ui.label("2. Turn on Enable Remote Play.");
        ui.label("3. Choose Pair Device, and type the 8-digit number here.");
        ui.add_space(4.0);
        pin_form(ui, idle, (addr, pin), on.len() > 1, action);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, kittest::Queryable};
    use psconnector::{Options, ddp, profile};

    use super::super::{Msg, StreamPick};
    use super::*;
    use crate::quality::Quality;

    fn first_run(rt: &tokio::runtime::Runtime) -> Setup {
        let stream = StreamPick { opts: Options::default(), quality: Quality::Hd1080, bitrate_kbps: None };
        let mut s = Setup::idle(rt.handle().clone(), stream);
        // whatever this computer has paired
        s.first_pairing = true;
        s.account = None;
        s
    }

    fn answer(code: u16, id: &str) -> ddp::Status {
        ddp::Status {
            code,
            fields: [("host-id", id), ("host-name", "PS5-123")].map(|(k, v)| (k.into(), v.into())).into(),
        }
    }

    /// Goes through the steps as a player does; each opens once the one before is done.
    #[test]
    fn the_steps_open_one_after_the_other() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut h =
            Harness::builder().with_size(egui::vec2(620.0, 520.0)).with_accessibility_check(false).build_ui_state(
                |ui, s: &mut Setup| {
                    crate::app::setup_fonts(ui.ctx());
                    theme::apply(ui.ctx());
                    let mut action = None;
                    s.draw(ui, true, &mut action);
                    if let Some(a) = action {
                        a(s);
                    }
                },
                first_run(&rt),
            );
        let shot = |h: &mut Harness<'_, Setup>, name: &str| {
            if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOTS") {
                h.render().unwrap().save(format!("{to}/first-pairing-{name}.png")).unwrap();
            }
        };
        h.run_steps(3);
        // the step's title and its button
        assert_eq!(h.query_all_by_label("Sign in to PSN").count(), 2);
        assert!(h.query_by_label("Pair").is_none());
        shot(&mut h, "1");

        let user = profile::User { online_id: "player".into(), account_id: String::new(), hosts: Vec::new() };
        h.state_mut().account = Some((user, false));
        h.state_mut().handle(Msg::Found(Vec::new()));
        h.run_steps(3);
        assert!(h.query_by_label_contains("No PS5 found yet").is_some());
        shot(&mut h, "2-none");
        h.state_mut().add_status("192.0.2.1", &answer(620, "a"), None);
        h.run_steps(3);
        assert!(h.query_by_label_contains("PS5-123 is in rest mode").is_some());
        shot(&mut h, "2-rest");

        h.state_mut().handle(Msg::Watched("192.0.2.1".into(), Some(answer(200, "a"))));
        h.run_steps(3);
        assert!(h.query_by_label_contains("Choose Pair Device").is_some());
        assert!(h.query_by_label("Pair").is_some());
        shot(&mut h, "3");
    }

    #[test]
    fn with_two_consoles_on_the_player_picks_one() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut s = first_run(&rt);
        s.add_status("192.0.2.1", &answer(200, "a"), None);
        s.add_status("192.0.2.2", &answer(200, "b"), None);
        // typing an address picks it too, and no error says to press a button that is not there
        s.handle(Msg::Status("192.0.2.2".into(), Ok(answer(200, "b"))));
        assert_eq!(s.pair.as_ref().map(|p| p.0.as_str()), Some("192.0.2.2"));
        assert!(s.error.is_none());
    }

    #[test]
    fn a_step_opens_after_the_ones_before() {
        assert_eq!(steps(false, false), [Step::Now, Step::Later, Step::Later]);
        assert_eq!(steps(false, true), [Step::Now, Step::Done, Step::Later]);
        assert_eq!(steps(true, false), [Step::Done, Step::Now, Step::Later]);
        assert_eq!(steps(true, true), [Step::Done, Step::Done, Step::Now]);
    }
}
