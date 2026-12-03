//! Profiles: one TOML file per application.
//!
//! ```toml
//! name = "Path of Exile 2"
//! match = ["steam_app_2694490"]
//!
//! [buttons]
//! BTN_SIDE = "KEY_1"                       # shorthand: hold, like a plain remap
//! BTN_EXTRA = { keys = "KEY_LEFTCTRL+KEY_2", mode = "repeat", count = 5, delay_ms = [100, 900] }
//! BTN_MIDDLE = { keys = "KEY_1, KEY_2, KEY_3", mode = "toggle", delay_ms = 150 }
//! ```
//!
//! `match` entries name a window class, resource name or whole title, any case
//! ("`steam_app_899770`", "Diablo IV"). A title match wins over a class match, for
//! games that share a class, like Lutris/umu ones (all `steam_app_default`). An
//! entry starting with "title:" is compared to the title only.
//!
//! Modes: hold (key follows the button), once (one tap per click; delay = how
//! long it stays down), toggle (tap every delay until clicked again), repeat
//! (count taps, delay apart; clicking again cancels). `delay_ms` is a number or a
//! `[min, max]` range sampled for every tap.
//!
//! "," in `keys` makes a sequence: the steps are tapped one after another,
//! `delay_ms` apart. Hold and once play it once per click, toggle loops it,
//! repeat plays it `count` times.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::keys::{Code, Combo, code_of, format_combo, is_button, name_of, parse_combo};

/// Separates the steps of a sequence in `keys`.
pub const STEP_SEPARATOR: char = ',';
use crate::random::Random;
use crate::tomlw::{toml_str, toml_str_list, write_atomic};

pub const DEFAULT_DELAY_MS: u32 = 50;
/// A tap shorter than this is easy for games to miss.
pub const MIN_TIMED_DELAY_MS: u32 = 10;
pub const MAX_DELAY_MS: u32 = 60_000;
pub const MAX_COUNT: u32 = 1000;
pub const TITLE_PREFIX: &str = "title:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileError(pub String);

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProfileError {}

/// A mode without its data: the file's `mode` names and the window's mode picker.
/// An action carries a [`Play`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Hold,
    Once,
    Toggle,
    Repeat,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Hold, Mode::Once, Mode::Toggle, Mode::Repeat];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Hold => "hold",
            Mode::Once => "once",
            Mode::Toggle => "toggle",
            Mode::Repeat => "repeat",
        }
    }

    fn parse(text: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delay {
    pub low_ms: u32,
    pub high_ms: u32,
}

impl Default for Delay {
    fn default() -> Self {
        Self::fixed(DEFAULT_DELAY_MS)
    }
}

impl Delay {
    pub const fn fixed(ms: u32) -> Self {
        Self {
            low_ms: ms,
            high_ms: ms,
        }
    }

    pub const fn range(low_ms: u32, high_ms: u32) -> Self {
        Self { low_ms, high_ms }
    }

    pub fn is_random(&self) -> bool {
        self.low_ms != self.high_ms
    }

    /// Seconds; uniform in `[low, high]` when it is a range.
    pub fn sample(&self, rng: &mut dyn Random) -> f64 {
        let low = f64::from(self.low_ms);
        if !self.is_random() {
            return low / 1000.0;
        }
        rng.uniform(low, f64::from(self.high_ms)) / 1000.0
    }
}

/// What a click does, with the repeat count only where it means something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Play {
    /// The keys follow the button; a sequence plays once per click.
    Hold,
    Once,
    Toggle,
    /// The keys (the whole sequence) this many times per click.
    Repeat(NonZeroU32),
}

impl Play {
    /// `count` is read for [`Mode::Repeat`] only; 0 counts as 1.
    pub fn new(mode: Mode, count: u32) -> Self {
        match mode {
            Mode::Hold => Play::Hold,
            Mode::Once => Play::Once,
            Mode::Toggle => Play::Toggle,
            Mode::Repeat => Play::Repeat(NonZeroU32::new(count).unwrap_or(NonZeroU32::MIN)),
        }
    }

    pub fn mode(self) -> Mode {
        match self {
            Play::Hold => Mode::Hold,
            Play::Once => Mode::Once,
            Play::Toggle => Mode::Toggle,
            Play::Repeat(_) => Mode::Repeat,
        }
    }

    /// Plays of the keys per click; `None` = until clicked again (toggle).
    pub fn plays(self) -> Option<NonZeroU32> {
        match self {
            Play::Hold | Play::Once => Some(NonZeroU32::MIN),
            Play::Repeat(count) => Some(count),
            Play::Toggle => None,
        }
    }
}

/// Keys pressed together, per step: one step for a plain remap, several for a
/// sequence. Never empty, so a step index taken round it is always in range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steps(Vec<Combo>);

impl Steps {
    pub fn one(keys: Combo) -> Self {
        Self(vec![keys])
    }

    /// `None` when there is no step.
    pub fn new(steps: Vec<Combo>) -> Option<Self> {
        (!steps.is_empty()).then_some(Self(steps))
    }

    pub fn as_slice(&self) -> &[Combo] {
        &self.0
    }

    pub fn is_sequence(&self) -> bool {
        self.0.len() > 1
    }

    /// Step `index`, counted round the sequence.
    pub fn step(&self, index: usize) -> &Combo {
        // never empty: the remainder is a valid index
        &self.0[index % self.0.len()]
    }

    /// The index after `index`; 0 after the last step.
    pub fn after(&self, index: usize) -> usize {
        (index + 1) % self.0.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub steps: Steps,
    pub play: Play,
    /// Gap between taps or steps; how long a single once-tap stays down. Unused
    /// by a plain hold, but kept so the file is written back as it was read.
    pub delay: Delay,
}

impl Action {
    /// A plain remap: the keys follow the button.
    pub fn hold(keys: Combo) -> Self {
        Self::timed(keys, Play::Hold, Delay::default())
    }

    pub fn timed(keys: Combo, play: Play, delay: Delay) -> Self {
        Self::sequence(Steps::one(keys), play, delay)
    }

    pub fn sequence(steps: Steps, play: Play, delay: Delay) -> Self {
        Self { steps, play, delay }
    }

    pub fn mode(&self) -> Mode {
        self.play.mode()
    }

    /// The keys follow the button (one step in hold mode); everything else is
    /// played over time.
    pub fn is_plain_hold(&self) -> bool {
        self.play == Play::Hold && !self.steps.is_sequence()
    }

    /// Played once per click, whatever the delay (once, or a sequence in hold mode).
    pub fn plays_once(&self) -> bool {
        matches!(self.play, Play::Once | Play::Hold)
    }

    /// Turbo/macro-like: games with strict `ToS` may forbid these.
    pub fn sends_several_inputs(&self) -> bool {
        self.steps.is_sequence() || matches!(self.play, Play::Toggle | Play::Repeat(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    pub name: String,
    pub matches: Vec<String>,
    pub buttons: BTreeMap<Code, Action>,
}

/// The title a "title:" entry asks for, or `None` for a plain entry.
pub fn match_title(entry: &str) -> Option<&str> {
    let prefix = entry.get(..TITLE_PREFIX.len())?;
    prefix
        .eq_ignore_ascii_case(TITLE_PREFIX)
        .then(|| entry[TITLE_PREFIX.len()..].trim())
}

/// `$XDG_CONFIG_HOME/linmbc/profiles`.
pub fn profiles_dir() -> PathBuf {
    crate::config::config_dir().join("profiles")
}

// --- reading ----------------------------------------------------------------

pub fn loads(text: &str) -> Result<Profile, ProfileError> {
    let data: Table = text
        .parse()
        .map_err(|e| ProfileError(format!("invalid TOML: {e}")))?;
    let name = match data.get("name") {
        Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
        _ => return Err(ProfileError("profile needs a non-empty 'name'".into())),
    };
    let matches = match data.get("match") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| ProfileError("'match' must be a list of strings".into()))?,
        Some(_) => return Err(ProfileError("'match' must be a list of strings".into())),
    };
    let buttons = match data.get("buttons") {
        None => BTreeMap::new(),
        Some(Value::Table(table)) => parse_buttons(table)?,
        Some(_) => return Err(ProfileError("'buttons' must be a table".into())),
    };
    Ok(Profile {
        name,
        matches,
        buttons,
    })
}

fn parse_buttons(table: &Table) -> Result<BTreeMap<Code, Action>, ProfileError> {
    let mut buttons = BTreeMap::new();
    for (source, value) in table {
        let parsed = code_of(source).map_err(|e| e.0).and_then(|code| {
            if !is_button(code) {
                return Err("source must be a mouse button (BTN_*)".to_owned());
            }
            Ok((code, parse_action(value)?))
        });
        let (code, action) = parsed.map_err(|e| ProfileError(format!("buttons.{source}: {e}")))?;
        buttons.insert(code, action);
    }
    Ok(buttons)
}

fn parse_action(value: &Value) -> Result<Action, String> {
    let table = match value {
        // a shorthand sequence gets the default delay as its gap
        Value::String(keys) => {
            return Ok(Action::sequence(
                parse_steps(keys)?,
                Play::Hold,
                Delay::default(),
            ));
        }
        Value::Table(table) => table,
        _ => return Err(r#"expected "KEY_1" or { keys = "KEY_1", mode = ... }"#.into()),
    };
    let mut unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|k| !["keys", "mode", "count", "delay_ms"].contains(k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(format!("unknown field(s): {}", unknown.join(", ")));
    }
    let Some(Value::String(keys)) = table.get("keys") else {
        return Err(r#""keys" is required, like "KEY_LEFTCTRL+KEY_2""#.into());
    };
    let mode = match table.get("mode") {
        None => Mode::Hold,
        Some(Value::String(text)) => Mode::parse(text).ok_or_else(mode_error)?,
        Some(_) => return Err(mode_error()),
    };
    let count = match table.get("count") {
        None => 1,
        Some(Value::Integer(n)) if (1..=i64::from(MAX_COUNT)).contains(n) => {
            u32::try_from(*n).map_err(|_| count_error())?
        }
        Some(_) => return Err(count_error()),
    };
    let steps = parse_steps(keys)?;
    let delay = parse_delay(
        table.get("delay_ms"),
        mode == Mode::Hold && !steps.is_sequence(),
    )?;
    Ok(Action::sequence(steps, Play::new(mode, count), delay))
}

/// `"KEY_1, KEY_LEFTCTRL+KEY_2"` -> one combo per step.
fn parse_steps(text: &str) -> Result<Steps, String> {
    let steps = text
        .split(STEP_SEPARATOR)
        .map(|step| parse_combo(step).map_err(|e| e.0))
        .collect::<Result<Vec<_>, _>>()?;
    // split() yields at least one part, so this is only a guard
    Steps::new(steps).ok_or_else(|| r#""keys" names no key"#.to_owned())
}

fn mode_error() -> String {
    let names: Vec<&str> = Mode::ALL.iter().map(|m| m.as_str()).collect();
    format!("mode must be one of: {}", names.join(", "))
}

fn count_error() -> String {
    format!("count must be a whole number from 1 to {MAX_COUNT}")
}

/// `plain_hold`: the keys follow the button, so the delay is unused and may be 0.
fn parse_delay(value: Option<&Value>, plain_hold: bool) -> Result<Delay, String> {
    let shape_error = || "delay_ms must be a number or [min, max]".to_owned();
    let (low, high) = match value {
        None => (i64::from(DEFAULT_DELAY_MS), i64::from(DEFAULT_DELAY_MS)),
        Some(Value::Integer(n)) => (*n, *n),
        Some(Value::Array(items)) => match items.as_slice() {
            [Value::Integer(low), Value::Integer(high)] => (*low, *high),
            _ => return Err(shape_error()),
        },
        Some(_) => return Err(shape_error()),
    };
    let minimum = if plain_hold { 0 } else { MIN_TIMED_DELAY_MS };
    if !(i64::from(minimum) <= low && low <= high && high <= i64::from(MAX_DELAY_MS)) {
        return Err(format!(
            "delay_ms must satisfy {minimum} <= min <= max <= {MAX_DELAY_MS}"
        ));
    }
    // both bounds are within 0..=MAX_DELAY_MS here
    let to_ms = |v: i64| u32::try_from(v).map_err(|_| shape_error());
    Ok(Delay::range(to_ms(low)?, to_ms(high)?))
}

// --- writing ----------------------------------------------------------------

fn dump_action(action: &Action) -> Result<String, ProfileError> {
    let steps = action
        .steps
        .as_slice()
        .iter()
        .map(|step| format_combo(step))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ProfileError(e.0))?;
    let keys = toml_str(&steps.join(&format!("{STEP_SEPARATOR} ")));
    if action.play == Play::Hold && action.delay == Delay::default() {
        return Ok(keys);
    }
    let mut fields = vec![
        format!("keys = {keys}"),
        format!(r#"mode = "{}""#, action.mode().as_str()),
    ];
    if let Play::Repeat(count) = action.play {
        fields.push(format!("count = {count}"));
    }
    let delay = action.delay;
    let delay_text = if delay.is_random() {
        format!("[{}, {}]", delay.low_ms, delay.high_ms)
    } else {
        delay.low_ms.to_string()
    };
    fields.push(format!("delay_ms = {delay_text}"));
    Ok(format!("{{ {} }}", fields.join(", ")))
}

pub fn dumps(profile: &Profile) -> Result<String, ProfileError> {
    let mut lines = vec![
        format!("name = {}", toml_str(&profile.name)),
        format!("match = {}", toml_str_list(&profile.matches)),
        String::new(),
        "[buttons]".to_owned(),
    ];
    for (code, action) in &profile.buttons {
        let name = name_of(*code).map_err(|e| ProfileError(e.0))?;
        lines.push(format!("{name} = {}", dump_action(action)?));
    }
    Ok(lines.join("\n") + "\n")
}

pub fn load(path: &Path) -> Result<Profile, ProfileError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ProfileError(format!("{}: {e}", path.display())))?;
    loads(&text).map_err(|e| ProfileError(format!("{}: {e}", path.display())))
}

pub fn save(profile: &Profile, path: &Path) -> Result<(), ProfileError> {
    let text = dumps(profile)?;
    write_atomic(path, &text).map_err(|e| ProfileError(format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::code::*;
    use crate::random::SplitMix64;

    const SAMPLE: &str = r#"
name = "Path of Exile 2"
match = ["steam_app_2694490"]

[buttons]
BTN_SIDE = "KEY_1"
BTN_EXTRA = { keys = "KEY_LEFTCTRL+KEY_2", mode = "repeat", count = 5, delay_ms = [100, 900] }
BTN_MIDDLE = { keys = "KEY_Q", mode = "toggle", delay_ms = 50 }
"#;

    #[test]
    fn loads_parses_shorthand_and_full_actions() {
        let p = loads(SAMPLE).unwrap();
        assert_eq!(p.name, "Path of Exile 2");
        assert_eq!(p.matches, vec!["steam_app_2694490"]);
        assert_eq!(p.buttons[&BTN_SIDE], Action::hold(vec![KEY_1]));
        assert_eq!(
            p.buttons[&BTN_EXTRA],
            Action::timed(
                vec![KEY_LEFTCTRL, KEY_2],
                Play::new(Mode::Repeat, 5),
                Delay::range(100, 900)
            )
        );
        assert_eq!(
            p.buttons[&BTN_MIDDLE],
            Action::timed(vec![KEY_Q], Play::Toggle, Delay::fixed(50))
        );
    }

    #[test]
    fn a_comma_separates_the_steps_of_a_sequence() {
        let p = loads(
            "name = \"x\"\n[buttons]\n\
             BTN_SIDE = { keys = \"KEY_1, KEY_LEFTCTRL+KEY_2,KEY_Q\", mode = \"once\", delay_ms = 120 }",
        )
        .unwrap();
        assert_eq!(
            p.buttons[&BTN_SIDE].steps.as_slice(),
            [vec![KEY_1], vec![KEY_LEFTCTRL, KEY_2], vec![KEY_Q]]
        );
        assert!(p.buttons[&BTN_SIDE].sends_several_inputs());
    }

    #[test]
    fn a_sequence_round_trips_with_comma_and_space() {
        let p = Profile {
            name: "x".into(),
            buttons: BTreeMap::from([(
                BTN_SIDE,
                Action::sequence(
                    Steps::new(vec![vec![KEY_1], vec![KEY_LEFTCTRL, KEY_2]]).unwrap(),
                    Play::Toggle,
                    Delay::fixed(200),
                ),
            )]),
            ..Profile::default()
        };
        let text = dumps(&p).unwrap();
        assert!(
            text.contains(r#"keys = "KEY_1, KEY_LEFTCTRL+KEY_2""#),
            "{text}"
        );
        assert_eq!(loads(&text), Ok(p));
    }

    #[test]
    fn a_sequence_needs_a_gap_between_steps_even_in_hold_mode() {
        let shorthand =
            "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1, KEY_2\", delay_ms = 0 }";
        let error = loads(shorthand).unwrap_err().0;
        assert!(error.contains("delay_ms"), "{error}");
        for empty in ["KEY_1,", ", KEY_1", "KEY_1,,KEY_2"] {
            let text = format!("name = \"x\"\n[buttons]\nBTN_SIDE = \"{empty}\"");
            assert!(loads(&text).is_err(), "{empty}");
        }
    }

    #[test]
    fn buttons_and_match_are_optional() {
        let p = loads(r#"name = "Desktop""#).unwrap();
        assert_eq!(p.matches, Vec::<String>::new());
        assert!(p.buttons.is_empty());
    }

    #[test]
    fn dumps_round_trips_including_quotes_unicode_and_modes() {
        let p = Profile {
            name: "Diablo \"IV\" – ção".into(),
            matches: vec!["steam_app_2344520".into(), "diablo iv.exe".into()],
            buttons: BTreeMap::from([
                (BTN_SIDE, Action::hold(vec![KEY_LEFTSHIFT, KEY_A])),
                (
                    BTN_EXTRA,
                    Action::timed(vec![KEY_1], Play::Once, Delay::fixed(80)),
                ),
                (
                    BTN_MIDDLE,
                    Action::timed(
                        vec![KEY_2],
                        Play::new(Mode::Repeat, 3),
                        Delay::range(100, 900),
                    ),
                ),
            ]),
        };
        assert_eq!(loads(&dumps(&p).unwrap()), Ok(p));
    }

    #[test]
    fn hold_with_default_delay_is_written_as_shorthand() {
        let p = Profile {
            name: "x".into(),
            buttons: BTreeMap::from([(BTN_SIDE, Action::hold(vec![KEY_1]))]),
            ..Profile::default()
        };
        assert!(dumps(&p).unwrap().contains(r#"BTN_SIDE = "KEY_1""#));
    }

    #[test]
    fn invalid_profiles_name_the_problem() {
        let cases = [
            ("name = ", "TOML"),
            ("match = []", "name"),
            (r#"name = """#, "name"),
            ("name = \"x\"\nmatch = \"notalist\"", "match"),
            ("name = \"x\"\n[buttons]\nKEY_A = \"KEY_1\"", "KEY_A"),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = \"KEY_NOPE\"",
                "BTN_SIDE",
            ),
            ("name = \"x\"\n[buttons]\nBTN_SIDE = 3", "BTN_SIDE"),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1\", mode = \"spin\" }",
                "mode",
            ),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1\", mode = \"repeat\", count = 0 }",
                "count",
            ),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1\", delay_ms = [900, 100] }",
                "delay",
            ),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1\", mode = \"toggle\", delay_ms = 1 }",
                "delay",
            ),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { mode = \"once\" }",
                "keys",
            ),
            (
                "name = \"x\"\n[buttons]\nBTN_SIDE = { keys = \"KEY_1\", extra = 1 }",
                "extra",
            ),
        ];
        for (text, fragment) in cases {
            let error = loads(text).unwrap_err().0;
            assert!(error.contains(fragment), "{text:?}: {error}");
        }
    }

    #[test]
    fn only_toggle_and_repeat_send_several_inputs() {
        let with = |mode| Action::timed(vec![KEY_1], Play::new(mode, 2), Delay::default());
        assert!(!with(Mode::Hold).sends_several_inputs());
        assert!(!with(Mode::Once).sends_several_inputs());
        assert!(with(Mode::Toggle).sends_several_inputs());
        assert!(with(Mode::Repeat).sends_several_inputs());
    }

    #[test]
    fn steps_are_never_empty_and_any_index_lands_on_a_step() {
        assert_eq!(Steps::new(Vec::new()), None);
        let steps = Steps::new(vec![vec![KEY_1], vec![KEY_2]]).unwrap();
        assert_eq!(steps.step(0), &vec![KEY_1]);
        assert_eq!(steps.step(3), &vec![KEY_2]);
        assert_eq!(steps.after(0), 1);
        assert_eq!(steps.after(1), 0);
        let one = Steps::one(vec![KEY_Q]);
        assert!(!one.is_sequence());
        assert_eq!(one.after(0), 0);
    }

    #[test]
    fn only_repeat_keeps_a_count_and_never_zero() {
        assert_eq!(Play::new(Mode::Toggle, 5), Play::Toggle);
        assert_eq!(Play::new(Mode::Repeat, 0), Play::new(Mode::Repeat, 1));
        assert_eq!(
            Play::new(Mode::Repeat, 5).plays().map(NonZeroU32::get),
            Some(5)
        );
        assert_eq!(Play::Toggle.plays(), None);
        for mode in Mode::ALL {
            assert_eq!(Play::new(mode, 3).mode(), mode);
        }
        // a count outside repeat is dropped, so the file is written without it
        let text = "name = \"x\"\n[buttons]\n\
                    BTN_SIDE = { keys = \"KEY_1\", mode = \"toggle\", count = 5, delay_ms = 100 }";
        let p = loads(text).unwrap();
        assert_eq!(p.buttons[&BTN_SIDE].play, Play::Toggle);
        assert!(!dumps(&p).unwrap().contains("count"));
    }

    #[test]
    fn delay_sample_stays_in_range_and_fixed_is_exact() {
        let mut rng = SplitMix64::new(1);
        assert!((Delay::fixed(50).sample(&mut rng) - 0.05).abs() < f64::EPSILON);
        let samples: Vec<f64> = (0..200)
            .map(|_| Delay::range(100, 900).sample(&mut rng))
            .collect();
        assert!(samples.iter().all(|s| (0.1..=0.9).contains(s)));
        let spread = samples.iter().copied().fold(f64::MIN, f64::max)
            - samples.iter().copied().fold(f64::MAX, f64::min);
        assert!(spread > 0.5);
    }

    #[test]
    fn save_then_load_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let p = Profile {
            name: "Last Epoch".into(),
            buttons: BTreeMap::from([(BTN_EXTRA, Action::hold(vec![KEY_E]))]),
            ..Profile::default()
        };
        let path = dir.path().join("last-epoch.toml");
        save(&p, &path).unwrap();
        assert_eq!(load(&path), Ok(p));
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn load_error_mentions_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.toml");
        std::fs::write(&path, "name = ").unwrap();
        assert!(load(&path).unwrap_err().0.contains("broken.toml"));
    }

    #[test]
    fn match_title_reads_the_prefix_in_any_case() {
        assert_eq!(match_title("title:Diablo IV"), Some("Diablo IV"));
        assert_eq!(match_title("TITLE: Diablo IV "), Some("Diablo IV"));
        assert_eq!(match_title("steam_app_1"), None);
        assert_eq!(match_title("tít"), None); // shorter than the prefix, not ASCII
    }
}
