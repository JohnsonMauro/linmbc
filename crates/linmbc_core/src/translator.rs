//! Frame translation: buffers one evdev frame, runs button actions, and emits a
//! SYN per touched virtual device (keyboard first, then mouse).

use std::collections::HashMap;

use crate::actions::ActionRunner;
use crate::keys::{Code, is_button};
use crate::profile::Action;
use crate::remap::Output;

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;

/// Buttons the virtual mouse declares: the `BTN_MISC` (`BTN_0..BTN_9`) and
/// `BTN_MOUSE` blocks. uinput drops undeclared codes, so a grabbed mouse's
/// button outside them would vanish.
pub const VIRTUAL_MOUSE_BUTTONS: std::ops::RangeInclusive<Code> = 0x100..=0x11f;
/// Relative axes the virtual mouse declares: every `REL_*` from `REL_X` to
/// `REL_HWHEEL_HI_RES` except `REL_RESERVED` (0x0a).
pub const VIRTUAL_MOUSE_AXES: [u16; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12];
pub const EV_MSC: u16 = 4;
pub const SYN_REPORT: u16 = 0;

/// The two virtual devices every grabbed mouse writes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Keyboard,
    Mouse,
}

/// SYN order at the end of a frame.
const SYN_ORDER: [Target; 2] = [Target::Keyboard, Target::Mouse];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InEvent {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
    /// Kernel event time, seconds.
    pub timestamp: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutEvent {
    pub target: Target,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// One press or release of a physical button, for the log and the GUI.
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonRecord {
    pub source: Code,
    pub value: i32,
    pub output: Output,
    /// Kernel event time, seconds (REALTIME or MONOTONIC, see `latency_seconds`).
    pub timestamp: f64,
}

pub type Clock = Box<dyn Fn() -> f64 + Send>;

pub struct FrameTranslator {
    runner: ActionRunner,
    clock: Clock,
    pending: Vec<OutEvent>,
    records: Vec<ButtonRecord>,
}

impl std::fmt::Debug for FrameTranslator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameTranslator")
            .field("runner", &self.runner)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl FrameTranslator {
    pub fn new(runner: ActionRunner, clock: Clock) -> Self {
        Self {
            runner,
            clock,
            pending: Vec::new(),
            records: Vec::new(),
        }
    }

    pub fn runner_mut(&mut self) -> &mut ActionRunner {
        &mut self.runner
    }

    pub fn feed(&mut self, event: InEvent) -> Vec<OutEvent> {
        match event.kind {
            EV_SYN if event.code == SYN_REPORT => self.flush(),
            // scan codes would describe the original button, not the output
            EV_SYN | EV_MSC => Vec::new(),
            EV_KEY => {
                let output = self.runner.key(event.code, event.value, (self.clock)());
                self.pending
                    .extend(output.iter().map(|&(c, v)| route(c, v)));
                if matches!(event.value, 0 | 1) {
                    self.records.push(ButtonRecord {
                        source: event.code,
                        value: event.value,
                        output,
                        timestamp: event.timestamp,
                    });
                }
                Vec::new()
            }
            kind => {
                let out = OutEvent {
                    target: Target::Mouse,
                    kind,
                    code: event.code,
                    value: event.value,
                };
                self.pending.push(out);
                Vec::new()
            }
        }
    }

    /// Timed taps (once/toggle/repeat) that are due now, as their own frames.
    pub fn tick(&mut self) -> Vec<OutEvent> {
        let out = self.runner.tick((self.clock)());
        self.pending
            .extend(out.into_iter().map(|(c, v)| route(c, v)));
        self.flush()
    }

    pub fn next_deadline(&self) -> Option<f64> {
        self.runner.next_deadline()
    }

    pub fn is_looping(&self) -> bool {
        self.runner.is_looping()
    }

    /// Swap the profile; keys of loops that stop are released in this frame.
    pub fn set_actions(&mut self, actions: HashMap<Code, Action>) -> Vec<OutEvent> {
        let released = self.runner.set_actions(actions);
        self.pending
            .extend(released.into_iter().map(|(c, v)| route(c, v)));
        self.flush()
    }

    pub fn release_all(&mut self) -> Vec<OutEvent> {
        let released = self.runner.release_all();
        self.pending
            .extend(released.into_iter().map(|(c, v)| route(c, v)));
        self.flush()
    }

    pub fn take_button_records(&mut self) -> Vec<ButtonRecord> {
        std::mem::take(&mut self.records)
    }

    fn flush(&mut self) -> Vec<OutEvent> {
        let mut out = std::mem::take(&mut self.pending);
        for target in SYN_ORDER {
            if out.iter().any(|e| e.target == target) {
                out.push(OutEvent {
                    target,
                    kind: EV_SYN,
                    code: SYN_REPORT,
                    value: 0,
                });
            }
        }
        out
    }
}

fn route(code: Code, value: i32) -> OutEvent {
    let target = if is_button(code) {
        Target::Mouse
    } else {
        Target::Keyboard
    };
    OutEvent {
        target,
        kind: EV_KEY,
        code,
        value,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::keys::code::*;
    use crate::profile::{Delay, Play};
    use crate::random::SplitMix64;

    const REL_X: u16 = 0;
    const REL_Y: u16 = 1;
    const REL_WHEEL: u16 = 8;
    const REL_WHEEL_HI_RES: u16 = 11;
    const MSC_SCAN: u16 = 4;

    fn ev(kind: u16, code: u16, value: i32) -> InEvent {
        InEvent {
            kind,
            code,
            value,
            timestamp: 100.0,
        }
    }

    fn syn() -> InEvent {
        ev(EV_SYN, SYN_REPORT, 0)
    }

    fn out(target: Target, kind: u16, code: u16, value: i32) -> OutEvent {
        OutEvent {
            target,
            kind,
            code,
            value,
        }
    }

    fn translator(pairs: Vec<(Code, Action)>) -> FrameTranslator {
        let runner =
            ActionRunner::with_rng(pairs.into_iter().collect(), Box::new(SplitMix64::new(1)));
        FrameTranslator::new(runner, Box::new(|| 0.0))
    }

    fn feed_all(tr: &mut FrameTranslator, events: &[InEvent]) -> Vec<OutEvent> {
        events.iter().flat_map(|e| tr.feed(*e)).collect()
    }

    use Target::{Keyboard, Mouse};

    #[test]
    fn motion_frame_goes_to_virtual_mouse() {
        let mut tr = translator(vec![]);
        let got = feed_all(
            &mut tr,
            &[ev(EV_REL, REL_X, 5), ev(EV_REL, REL_Y, -2), syn()],
        );
        assert_eq!(
            got,
            vec![
                out(Mouse, EV_REL, REL_X, 5),
                out(Mouse, EV_REL, REL_Y, -2),
                out(Mouse, EV_SYN, SYN_REPORT, 0)
            ]
        );
    }

    #[test]
    fn remapped_button_goes_to_virtual_keyboard_with_its_own_syn() {
        let mut tr = translator(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        let got = feed_all(
            &mut tr,
            &[
                ev(EV_MSC, MSC_SCAN, 0x90004),
                ev(EV_KEY, BTN_SIDE, 1),
                ev(EV_REL, REL_X, 1),
                syn(),
            ],
        );
        assert_eq!(
            got,
            vec![
                out(Keyboard, EV_KEY, KEY_1, 1),
                out(Mouse, EV_REL, REL_X, 1),
                out(Keyboard, EV_SYN, SYN_REPORT, 0),
                out(Mouse, EV_SYN, SYN_REPORT, 0),
            ]
        );
    }

    #[test]
    fn button_to_button_remap_stays_on_mouse() {
        let mut tr = translator(vec![(BTN_SIDE, Action::hold(vec![BTN_MIDDLE]))]);
        let got = feed_all(&mut tr, &[ev(EV_KEY, BTN_SIDE, 1), syn()]);
        assert_eq!(
            got,
            vec![
                out(Mouse, EV_KEY, BTN_MIDDLE, 1),
                out(Mouse, EV_SYN, SYN_REPORT, 0)
            ]
        );
    }

    #[test]
    fn wheel_axes_pass_through_unchanged() {
        let mut tr = translator(vec![]);
        let got = feed_all(
            &mut tr,
            &[
                ev(EV_REL, REL_WHEEL, 1),
                ev(EV_REL, REL_WHEEL_HI_RES, 120),
                syn(),
            ],
        );
        assert_eq!(
            got[..2],
            [
                out(Mouse, EV_REL, REL_WHEEL, 1),
                out(Mouse, EV_REL, REL_WHEEL_HI_RES, 120)
            ]
        );
    }

    #[test]
    fn empty_frame_emits_nothing() {
        let mut tr = translator(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        tr.feed(ev(EV_KEY, BTN_SIDE, 0)); // release without press: dropped
        assert_eq!(tr.feed(syn()), vec![]);
    }

    #[test]
    fn button_events_are_recorded_with_their_kernel_time() {
        let mut tr = translator(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        feed_all(&mut tr, &[ev(EV_KEY, BTN_SIDE, 1), syn()]);
        let records = tr.take_button_records();
        assert_eq!(
            records,
            vec![ButtonRecord {
                source: BTN_SIDE,
                value: 1,
                output: vec![(KEY_1, 1)],
                timestamp: 100.0
            }]
        );
        assert_eq!(tr.take_button_records(), vec![]);
    }

    #[test]
    fn autorepeat_is_not_recorded() {
        let mut tr = translator(vec![]);
        feed_all(
            &mut tr,
            &[ev(EV_KEY, BTN_SIDE, 1), ev(EV_KEY, BTN_SIDE, 2), syn()],
        );
        assert_eq!(tr.take_button_records().len(), 1);
    }

    #[test]
    fn release_all_flushes_held_keys_as_frames() {
        let mut tr = translator(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        feed_all(
            &mut tr,
            &[ev(EV_KEY, BTN_SIDE, 1), ev(EV_KEY, BTN_LEFT, 1), syn()],
        );
        let got = tr.release_all();
        assert!(got.contains(&out(Keyboard, EV_KEY, KEY_1, 0)));
        assert!(got.contains(&out(Mouse, EV_KEY, BTN_LEFT, 0)));
        assert_eq!(
            got[got.len() - 2..],
            [
                out(Keyboard, EV_SYN, SYN_REPORT, 0),
                out(Mouse, EV_SYN, SYN_REPORT, 0)
            ]
        );
    }

    #[test]
    fn timed_taps_come_out_of_tick_as_keyboard_frames() {
        let now = Arc::new(Mutex::new(0.0));
        let clock_now = Arc::clone(&now);
        let action = Action::timed(vec![KEY_1], Play::Once, Delay::fixed(80));
        let runner = ActionRunner::with_rng(
            HashMap::from([(BTN_SIDE, action)]),
            Box::new(SplitMix64::new(1)),
        );
        let mut tr = FrameTranslator::new(runner, Box::new(move || *clock_now.lock().unwrap()));
        let got = feed_all(&mut tr, &[ev(EV_KEY, BTN_SIDE, 1), syn()]);
        assert_eq!(
            got,
            vec![
                out(Keyboard, EV_KEY, KEY_1, 1),
                out(Keyboard, EV_SYN, SYN_REPORT, 0)
            ]
        );
        assert!((tr.next_deadline().unwrap() - 0.08).abs() < 1e-9);
        *now.lock().unwrap() = 0.05;
        assert_eq!(tr.tick(), vec![]);
        *now.lock().unwrap() = 0.08;
        assert_eq!(
            tr.tick(),
            vec![
                out(Keyboard, EV_KEY, KEY_1, 0),
                out(Keyboard, EV_SYN, SYN_REPORT, 0)
            ]
        );
        assert_eq!(tr.next_deadline(), None);
    }

    #[test]
    fn switching_actions_releases_a_running_loop_as_a_frame() {
        let loop_action = Action::timed(vec![KEY_1], Play::Toggle, Delay::fixed(100));
        let mut tr = translator(vec![(BTN_SIDE, loop_action)]);
        feed_all(&mut tr, &[ev(EV_KEY, BTN_SIDE, 1), syn()]); // loop on, KEY_1 down
        assert_eq!(
            tr.set_actions(HashMap::new()),
            vec![
                out(Keyboard, EV_KEY, KEY_1, 0),
                out(Keyboard, EV_SYN, SYN_REPORT, 0)
            ]
        );
        assert_eq!(tr.next_deadline(), None);
    }

    #[test]
    fn every_mouse_button_and_axis_a_mouse_can_send_is_declared_on_the_virtual_mouse() {
        // uinput drops codes the device did not declare: a grabbed mouse's
        // BTN_0 or REL_DIAL would vanish silently
        for code in 0x100..=0x11f {
            if is_button(code) {
                assert_eq!(route(code, 1).target, Target::Mouse, "{code:#x}");
                assert!(VIRTUAL_MOUSE_BUTTONS.contains(&code), "{code:#x}");
            }
        }
        for axis in 0..=0x0c_u16 {
            if axis != 0x0a {
                assert!(VIRTUAL_MOUSE_AXES.contains(&axis), "REL {axis:#x}");
            }
        }
        assert!(!VIRTUAL_MOUSE_AXES.contains(&0x0a)); // REL_RESERVED
    }
}
