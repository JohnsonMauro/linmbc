//! Profile actions over time: hold, once, toggle loop, repeat N, with (random) delays.
//! A sequence (several steps) is played step by step, the delay apart; a play of
//! the whole sequence counts as one tap for once/repeat.
//!
//! Pure state machine: the caller passes `now` (seconds, monotonic) and asks for
//! `next_deadline()`; the daemon arms a timer for it and calls `tick()`. Tests use
//! plain numbers for time and a seeded RNG.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;

use crate::keys::Code;
use crate::profile::{Action, Play};
use crate::random::{Random, SplitMix64};
use crate::remap::{DOWN, Output, Remapper, UP};

/// How long a repeated tap stays down (capped at half the interval).
pub const TAP_HOLD_S: f64 = 0.03;

#[derive(Debug)]
struct Job {
    action: Action,
    /// Index into `action.steps` of the step being (or about to be) tapped.
    step: usize,
    /// `None` = until stopped (toggle).
    remaining: Option<u32>,
    next_at: f64,
    pressed: bool,
    tap_started: f64,
    interval: f64,
}

pub struct ActionRunner {
    rng: Box<dyn Random + Send>,
    hold: Remapper,
    actions: HashMap<Code, Action>,
    /// Ordered by source code, so ticks are deterministic.
    jobs: BTreeMap<Code, Job>,
}

impl std::fmt::Debug for ActionRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionRunner")
            .field("actions", &self.actions)
            .field("jobs", &self.jobs)
            .finish_non_exhaustive()
    }
}

impl ActionRunner {
    pub fn new(actions: HashMap<Code, Action>) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() ^ u64::from(d.subsec_nanos()));
        Self::with_rng(actions, Box::new(SplitMix64::new(seed)))
    }

    pub fn with_rng(actions: HashMap<Code, Action>, rng: Box<dyn Random + Send>) -> Self {
        let mut runner = Self {
            rng,
            hold: Remapper::default(),
            actions: HashMap::new(),
            jobs: BTreeMap::new(),
        };
        runner.set_actions(actions);
        runner
    }

    /// Swap the profile; running loops stop. Held hold-buttons release on their own.
    pub fn set_actions(&mut self, actions: HashMap<Code, Action>) -> Output {
        let out = self.stop_all_jobs();
        let mapping = actions
            .iter()
            .filter(|(_, a)| a.is_plain_hold())
            .map(|(code, a)| (*code, a.steps.step(0).clone()))
            .collect();
        self.hold.set_mapping(mapping);
        self.actions = actions;
        out
    }

    pub fn key(&mut self, code: Code, value: i32, now: f64) -> Output {
        let action = self
            .actions
            .get(&code)
            .filter(|a| !a.is_plain_hold())
            .cloned();
        let Some(action) = action else {
            return self.hold.key(code, value);
        };
        if value == UP && self.hold.is_held(code) {
            return self.hold.key(code, value); // held as a hold before the profile changed
        }
        if value != DOWN {
            return Vec::new(); // timed modes act on the press only
        }
        if self.jobs.contains_key(&code) {
            if action.plays_once() {
                return Vec::new(); // tap still running
            }
            return self.stop_job(code); // toggle off / cancel repeat
        }
        let remaining = action.play.plays().map(NonZeroU32::get);
        let job = Job {
            action,
            step: 0,
            remaining,
            next_at: now,
            pressed: false,
            tap_started: 0.0,
            interval: 0.0,
        };
        self.jobs.insert(code, job);
        self.step(code, now)
    }

    pub fn tick(&mut self, now: f64) -> Output {
        let mut out = Output::new();
        let codes: Vec<Code> = self.jobs.keys().copied().collect();
        for code in codes {
            while let Some(at) = self
                .jobs
                .get(&code)
                .map(|j| j.next_at)
                .filter(|at| *at <= now)
            {
                out.extend(self.step(code, at));
            }
        }
        out
    }

    pub fn next_deadline(&self) -> Option<f64> {
        self.jobs.values().map(|j| j.next_at).min_by(f64::total_cmp)
    }

    /// A toggle loop or a repeat is playing, until it is clicked off or done: the
    /// tray shows it. Hold and once plays are left out: they end on their own.
    pub fn is_looping(&self) -> bool {
        self.jobs.values().any(|job| !job.action.plays_once())
    }

    pub fn release_all(&mut self) -> Output {
        let mut out = self.stop_all_jobs();
        out.extend(self.hold.release_all());
        out
    }

    // --- internals -------------------------------------------------------------

    fn step(&mut self, code: Code, at: f64) -> Output {
        let Some(job) = self.jobs.get_mut(&code) else {
            return Vec::new();
        };
        let keys = job.action.steps.step(job.step).clone();
        if !job.pressed {
            job.pressed = true;
            job.tap_started = at;
            let sample = job.action.delay.sample(self.rng.as_mut());
            if job.action.play == Play::Once && !job.action.steps.is_sequence() {
                job.next_at = at + sample; // a single once-tap stays down `delay`
            } else {
                job.interval = sample;
                job.next_at = at + TAP_HOLD_S.min(sample / 2.0);
            }
            return self.hold.acquire(&keys);
        }
        job.pressed = false;
        job.step = job.action.steps.after(job.step);
        let play_done = job.step == 0;
        let finished = match job.remaining.as_mut() {
            Some(remaining) if play_done => {
                *remaining = remaining.saturating_sub(1);
                *remaining == 0
            }
            _ => false,
        };
        if finished {
            self.jobs.remove(&code);
        } else {
            job.next_at = job.tap_started + job.interval;
        }
        self.hold.release(&keys)
    }

    fn stop_job(&mut self, code: Code) -> Output {
        match self.jobs.remove(&code) {
            Some(job) if job.pressed => self.hold.release(job.action.steps.step(job.step)),
            _ => Vec::new(),
        }
    }

    fn stop_all_jobs(&mut self) -> Output {
        let codes: Vec<Code> = self.jobs.keys().copied().collect();
        codes
            .into_iter()
            .flat_map(|code| self.stop_job(code))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::code::*;
    use crate::profile::{Delay, Mode, Steps};

    fn runner(pairs: Vec<(Code, Action)>) -> ActionRunner {
        ActionRunner::with_rng(pairs.into_iter().collect(), Box::new(SplitMix64::new(7)))
    }

    fn timed(keys: &[Code], mode: Mode, count: u32, delay: Delay) -> Action {
        Action::timed(keys.to_vec(), Play::new(mode, count), delay)
    }

    /// Run every deadline up to `until`; `(time in ms, code, value)`.
    fn drain(r: &mut ActionRunner, until: f64) -> Vec<(i64, Code, i32)> {
        let mut out = Vec::new();
        while let Some(t) = r.next_deadline().filter(|t| *t <= until) {
            #[allow(clippy::cast_possible_truncation)]
            let ms = (t * 1000.0).round() as i64;
            out.extend(r.tick(t).into_iter().map(|(c, v)| (ms, c, v)));
        }
        out
    }

    fn sorted(mut out: Output) -> Output {
        out.sort_unstable();
        out
    }

    #[test]
    fn hold_follows_the_button() {
        let mut r = runner(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        assert_eq!(r.key(BTN_SIDE, 1, 0.0), vec![(KEY_1, 1)]);
        assert_eq!(r.key(BTN_SIDE, 0, 0.5), vec![(KEY_1, 0)]);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn unmapped_button_passes_through() {
        let mut r = runner(vec![]);
        assert_eq!(r.key(BTN_LEFT, 1, 0.0), vec![(BTN_LEFT, 1)]);
        assert_eq!(r.key(BTN_LEFT, 0, 0.1), vec![(BTN_LEFT, 0)]);
    }

    #[test]
    fn once_taps_for_delay_and_ignores_release() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Once, 1, Delay::fixed(80)),
        )]);
        assert_eq!(r.key(BTN_SIDE, 1, 1.0), vec![(KEY_1, 1)]);
        assert_eq!(r.key(BTN_SIDE, 0, 1.01), vec![]);
        assert_eq!(drain(&mut r, 5.0), vec![(1080, KEY_1, 0)]);
    }

    #[test]
    fn repeat_sends_count_taps_spaced_by_delay() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Repeat, 3, Delay::fixed(100)),
        )]);
        let first = r.key(BTN_SIDE, 1, 0.0);
        let mut events: Vec<(i64, Code, i32)> = first.into_iter().map(|(c, v)| (0, c, v)).collect();
        events.extend(drain(&mut r, 5.0));
        let downs: Vec<i64> = events.iter().filter(|e| e.2 == 1).map(|e| e.0).collect();
        let ups: Vec<i64> = events.iter().filter(|e| e.2 == 0).map(|e| e.0).collect();
        assert_eq!(downs, vec![0, 100, 200]);
        assert_eq!(ups.len(), 3);
        assert!(downs.iter().zip(&ups).all(|(d, u)| u - d < 100));
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn clicking_again_cancels_a_running_repeat() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Repeat, 100, Delay::fixed(100)),
        )]);
        r.key(BTN_SIDE, 1, 0.0);
        drain(&mut r, 0.25);
        r.key(BTN_SIDE, 0, 0.26);
        let out = r.key(BTN_SIDE, 1, 0.3);
        assert!(!out.contains(&(KEY_1, 1)));
        assert!(drain(&mut r, 10.0).iter().all(|e| e.2 == 0));
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn toggle_loops_until_clicked_again_and_releases_held_key() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Toggle, 1, Delay::fixed(100)),
        )]);
        r.key(BTN_SIDE, 1, 0.0);
        r.key(BTN_SIDE, 0, 0.05);
        let taps: Vec<i64> = drain(&mut r, 1.0)
            .iter()
            .filter(|e| e.2 == 1)
            .map(|e| e.0)
            .collect();
        assert_eq!(
            taps,
            vec![100, 200, 300, 400, 500, 600, 700, 800, 900, 1000]
        );
        assert_eq!(r.key(BTN_SIDE, 1, 1.01), vec![(KEY_1, 0)]); // key is down at this moment
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn looping_lasts_while_a_toggle_or_repeat_plays() {
        let mut r = runner(vec![
            (
                BTN_SIDE,
                timed(&[KEY_1], Mode::Toggle, 1, Delay::fixed(100)),
            ),
            (
                BTN_EXTRA,
                timed(&[KEY_2], Mode::Repeat, 2, Delay::fixed(100)),
            ),
            (
                BTN_MIDDLE,
                timed(&[KEY_2], Mode::Once, 1, Delay::fixed(100)),
            ),
        ]);
        r.key(BTN_MIDDLE, 1, 0.0);
        assert!(!r.is_looping(), "a single tap is not a loop");
        drain(&mut r, 1.0);

        r.key(BTN_SIDE, 1, 1.0);
        assert!(r.is_looping());
        drain(&mut r, 1.5);
        r.key(BTN_SIDE, 0, 1.5);
        assert!(r.is_looping(), "a toggle plays until clicked again");
        r.key(BTN_SIDE, 1, 1.6);
        assert!(!r.is_looping());

        r.key(BTN_EXTRA, 1, 2.0);
        assert!(r.is_looping());
        drain(&mut r, 10.0);
        assert!(!r.is_looping(), "a repeat stops on its own");

        r.key(BTN_SIDE, 1, 11.0);
        r.set_actions(HashMap::new());
        assert!(!r.is_looping(), "a profile change stops the loop");
    }

    #[test]
    fn random_delay_spaces_taps_inside_the_range() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Toggle, 1, Delay::range(100, 900)),
        )]);
        r.key(BTN_SIDE, 1, 0.0);
        let mut taps = vec![0];
        taps.extend(drain(&mut r, 60.0).iter().filter(|e| e.2 == 1).map(|e| e.0));
        let gaps: Vec<i64> = taps.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.len() > 50);
        assert!(gaps.iter().all(|g| (99..=901).contains(g)), "{gaps:?}");
        let mut distinct = gaps.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(distinct.len() > 10); // really random, not fixed
    }

    fn seq(steps: &[&[Code]], mode: Mode, count: u32, ms: u32) -> Action {
        let steps = Steps::new(steps.iter().map(|s| s.to_vec()).collect()).unwrap();
        Action::sequence(steps, Play::new(mode, count), Delay::fixed(ms))
    }

    /// Every event of a click at 0 s and the deadlines after it.
    fn play(r: &mut ActionRunner, until: f64) -> Vec<(i64, Code, i32)> {
        let mut events: Vec<(i64, Code, i32)> = r
            .key(BTN_SIDE, 1, 0.0)
            .into_iter()
            .map(|(c, v)| (0, c, v))
            .collect();
        events.extend(
            r.key(BTN_SIDE, 0, 0.001)
                .into_iter()
                .map(|(c, v)| (1, c, v)),
        );
        events.extend(drain(r, until));
        events
    }

    fn downs(events: &[(i64, Code, i32)]) -> Vec<(i64, Code)> {
        events
            .iter()
            .filter(|e| e.2 == 1)
            .map(|e| (e.0, e.1))
            .collect()
    }

    #[test]
    fn once_plays_the_steps_in_order_spaced_by_the_delay() {
        let mut r = runner(vec![(
            BTN_SIDE,
            seq(
                &[&[KEY_1], &[KEY_LEFTCTRL, KEY_2], &[KEY_Q]],
                Mode::Once,
                1,
                100,
            ),
        )]);
        let events = play(&mut r, 5.0);
        assert_eq!(
            downs(&events),
            vec![(0, KEY_1), (100, KEY_LEFTCTRL), (100, KEY_2), (200, KEY_Q)]
        );
        // each step is released before the next one starts
        for key in [KEY_1, KEY_2, KEY_Q] {
            let down = events.iter().find(|e| e.1 == key && e.2 == 1).unwrap().0;
            let up = events.iter().find(|e| e.1 == key && e.2 == 0).unwrap().0;
            assert!(up > down && up - down < 100, "{key}: {down}..{up}");
        }
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn a_sequence_in_hold_mode_plays_once_per_click() {
        let mut r = runner(vec![(
            BTN_SIDE,
            seq(&[&[KEY_1], &[KEY_2]], Mode::Hold, 1, 50),
        )]);
        let events = play(&mut r, 5.0);
        assert_eq!(downs(&events), vec![(0, KEY_1), (50, KEY_2)]);
        assert_eq!(events.iter().filter(|e| e.2 == 0).count(), 2);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn toggle_loops_the_whole_sequence() {
        let mut r = runner(vec![(
            BTN_SIDE,
            seq(&[&[KEY_1], &[KEY_2]], Mode::Toggle, 1, 100),
        )]);
        let events = play(&mut r, 0.45);
        assert_eq!(
            downs(&events),
            vec![
                (0, KEY_1),
                (100, KEY_2),
                (200, KEY_1),
                (300, KEY_2),
                (400, KEY_1)
            ]
        );
        r.key(BTN_SIDE, 1, 0.46);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn repeat_plays_the_sequence_count_times() {
        let mut r = runner(vec![(
            BTN_SIDE,
            seq(&[&[KEY_1], &[KEY_2]], Mode::Repeat, 2, 100),
        )]);
        let events = play(&mut r, 5.0);
        let keys: Vec<Code> = downs(&events).into_iter().map(|d| d.1).collect();
        assert_eq!(keys, vec![KEY_1, KEY_2, KEY_1, KEY_2]);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn shared_key_between_hold_and_timed_job_is_not_released_early() {
        let mut r = runner(vec![
            (BTN_SIDE, Action::hold(vec![KEY_1])),
            (BTN_EXTRA, timed(&[KEY_1], Mode::Once, 1, Delay::fixed(50))),
        ]);
        r.key(BTN_SIDE, 1, 0.0);
        assert_eq!(r.key(BTN_EXTRA, 1, 0.1), vec![]); // KEY_1 already down
        assert_eq!(drain(&mut r, 1.0), vec![]); // tap ends, hold still owns KEY_1
        assert_eq!(r.key(BTN_SIDE, 0, 2.0), vec![(KEY_1, 0)]);
    }

    #[test]
    fn changing_actions_stops_jobs_and_releases_keys() {
        let mut r = runner(vec![(
            BTN_SIDE,
            timed(&[KEY_1], Mode::Toggle, 1, Delay::fixed(100)),
        )]);
        r.key(BTN_SIDE, 1, 0.0);
        assert_eq!(r.set_actions(HashMap::new()), vec![(KEY_1, 0)]);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn release_all_stops_everything() {
        let mut r = runner(vec![
            (BTN_SIDE, timed(&[KEY_1], Mode::Toggle, 1, Delay::default())),
            (BTN_EXTRA, Action::hold(vec![KEY_2])),
        ]);
        r.key(BTN_SIDE, 1, 0.0);
        r.key(BTN_EXTRA, 1, 0.0);
        assert_eq!(
            sorted(r.release_all()),
            sorted(vec![(KEY_1, 0), (KEY_2, 0)])
        );
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn button_held_as_hold_then_remapped_to_timed_releases_its_hold() {
        let mut r = runner(vec![(BTN_SIDE, Action::hold(vec![KEY_1]))]);
        r.key(BTN_SIDE, 1, 0.0);
        r.set_actions(HashMap::from([(
            BTN_SIDE,
            timed(&[KEY_2], Mode::Toggle, 1, Delay::default()),
        )]));
        assert_eq!(r.key(BTN_SIDE, 0, 0.2), vec![(KEY_1, 0)]);
    }
}
