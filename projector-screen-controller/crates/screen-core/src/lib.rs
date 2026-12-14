//! Pure-Rust hardware-independent motion control and safety interlock logic
//! for the ESP32_Relay_AC_X2 projector screen controller.
//!
//! Hardware interlock topology (ADR-0020):
//! - Relay 1 (`power`, GPIO 16): mains ON/OFF feeding Relay 2 COM.
//! - Relay 2 (`direction`, GPIO 17): NC = default Up, NO = default Down.
//! - Invariant: `direction` never toggles while `power` is `true`.

#![cfg_attr(not(test), no_std)]

pub mod mdns;
pub mod rate;
pub mod relays;

/// Constant-time byte-slice equality (for HTTP Basic Auth comparison).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = if a.len() > b.len() { a.len() } else { b.len() };
    let mut i = 0;
    while i < max_len {
        let x = if i < a.len() { a[i] } else { 0 };
        let y = if i < b.len() { b[i] } else { 0 };
        diff |= usize::from(x ^ y);
        i += 1;
    }
    diff == 0
}

pub const RELAY_SETTLE_MS: u64 = 100;
pub const REVERSE_GUARD_MS: u64 = 1000;

pub const TRAVEL_MIN_S: u16 = 5;
pub const TRAVEL_MAX_S: u16 = 120;
pub const DEFAULT_UP_MAX_S: u16 = 35;
pub const DEFAULT_DOWN_MAX_S: u16 = 35;

pub const JOG_MIN_MS: u16 = 100;
pub const JOG_MAX_MS: u16 = 5000;
pub const DEFAULT_JOG_MS: u16 = 750;

pub const AP_PASS_MIN_LEN: usize = 8;
pub const AP_PASS_MAX_LEN: usize = 63;

/// Validates a WPA2-Personal passphrase (8..=63 printable ASCII bytes).
/// Ensures the fallback standalone AP never degrades to an open network.
pub fn is_valid_ap_pass(pass: &str) -> bool {
    let bytes = pass.as_bytes();
    bytes.len() >= AP_PASS_MIN_LEN
        && bytes.len() <= AP_PASS_MAX_LEN
        && bytes.iter().all(|&b| (0x20..=0x7E).contains(&b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Up,
    Down,
    Stop,
    JogUp,
    JogDown,
}

impl Command {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Stop => "stop",
            Self::JogUp => "jog_up",
            Self::JogDown => "jog_down",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.eq_ignore_ascii_case("up")
            || s.eq_ignore_ascii_case("forward")
            || s.eq_ignore_ascii_case("fwd")
        {
            Some(Self::Up)
        } else if s.eq_ignore_ascii_case("down")
            || s.eq_ignore_ascii_case("reverse")
            || s.eq_ignore_ascii_case("rev")
        {
            Some(Self::Down)
        } else if s.eq_ignore_ascii_case("stop") || s.eq_ignore_ascii_case("off") {
            Some(Self::Stop)
        } else if s.eq_ignore_ascii_case("jog_up") || s.eq_ignore_ascii_case("jog-up") {
            Some(Self::JogUp)
        } else if s.eq_ignore_ascii_case("jog_down") || s.eq_ignore_ascii_case("jog-down") {
            Some(Self::JogDown)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionState {
    Idle,
    SettlingDir,
    MovingUp,
    MovingDown,
    ReversingWait,
    Stopping,
}

impl MotionState {
    /// Canonical MQTT state name (`<prefix>/state`).
    pub const fn mqtt_name(self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::MovingUp => "MOVING_UP",
            Self::MovingDown => "MOVING_DOWN",
            Self::SettlingDir | Self::ReversingWait | Self::Stopping => "SETTLING",
        }
    }

    /// Detailed state name for HTTP status and diagnostics.
    pub const fn detailed_name(self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::SettlingDir => "SETTLING_DIR",
            Self::MovingUp => "MOVING_UP",
            Self::MovingDown => "MOVING_DOWN",
            Self::ReversingWait => "REVERSING_WAIT",
            Self::Stopping => "STOPPING",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionEvent {
    None,
    StartedUp,
    StartedDown,
    StartedJogUp,
    StartedJogDown,
    ReversingGuard,
    Stopped,
    TimeoutUp,
    TimeoutDown,
    JogDone,
}

impl MotionEvent {
    pub const fn as_str(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::StartedUp => Some("UP"),
            Self::StartedDown => Some("DOWN"),
            Self::StartedJogUp => Some("JOG_UP"),
            Self::StartedJogDown => Some("JOG_DOWN"),
            Self::ReversingGuard => Some("REVERSING_GUARD"),
            Self::Stopped => Some("STOP"),
            Self::TimeoutUp => Some("TIMEOUT_UP"),
            Self::TimeoutDown => Some("TIMEOUT_DOWN"),
            Self::JogDone => Some("JOG_DONE"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayOutputs {
    /// Relay 1 (GPIO 16): Power ON/OFF.
    pub power: bool,
    /// Relay 2 (GPIO 17): Direction selector (LOW=NC, HIGH=NO).
    pub direction: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingConfig {
    pub up_max_s: u16,
    pub down_max_s: u16,
    pub jog_ms: u16,
    pub invert_dir: bool,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            up_max_s: DEFAULT_UP_MAX_S,
            down_max_s: DEFAULT_DOWN_MAX_S,
            jog_ms: DEFAULT_JOG_MS,
            invert_dir: false,
        }
    }
}

impl TimingConfig {
    pub fn clamped(self) -> Self {
        Self {
            up_max_s: self.up_max_s.clamp(TRAVEL_MIN_S, TRAVEL_MAX_S),
            down_max_s: self.down_max_s.clamp(TRAVEL_MIN_S, TRAVEL_MAX_S),
            jog_ms: self.jog_ms.clamp(JOG_MIN_MS, JOG_MAX_MS),
            invert_dir: self.invert_dir,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MotionController {
    cfg: TimingConfig,
    state: MotionState,
    target_dir: Option<Direction>,
    state_entered_ms: u64,
    active_duration_ms: u64,
    active_deadline_ms: u64,
    active_is_jog: bool,
    /// Timestamp when `power` transitioned `false -> true` for the current
    /// continuous energized interval. Cleared only when `power` goes `false`.
    energized_since_ms: Option<u64>,
    /// Timestamp when `power` last transitioned `true -> false`. Preserved across
    /// `Stopping`, `ReversingWait`, and `Idle` to enforce both the 100 ms power-off
    /// direction-settle window and the 1000 ms reversal guard.
    last_power_off_ms: Option<u64>,
    /// Direction of the most recent energized motion interval.
    last_motion_dir: Option<Direction>,
    /// Latched Relay 2 direction level. Never mutated while `power` is `true` or
    /// within `RELAY_SETTLE_MS` (100 ms) of `last_power_off_ms`.
    latched_dir_level: bool,
}

impl MotionController {
    pub fn new(cfg: TimingConfig) -> Self {
        Self {
            cfg: cfg.clamped(),
            state: MotionState::Idle,
            target_dir: None,
            state_entered_ms: 0,
            active_duration_ms: 0,
            active_deadline_ms: 0,
            active_is_jog: false,
            energized_since_ms: None,
            last_power_off_ms: None,
            last_motion_dir: None,
            latched_dir_level: false,
        }
    }

    pub fn config(&self) -> TimingConfig {
        self.cfg
    }

    pub fn update_config(&mut self, cfg: TimingConfig) {
        self.cfg = cfg.clamped();
    }

    pub fn state(&self) -> MotionState {
        self.state
    }

    pub fn is_moving(&self) -> bool {
        matches!(self.state, MotionState::MovingUp | MotionState::MovingDown)
    }

    /// Maximum continuous energized time (ms) permitted for `dir` without
    /// de-energizing Relay 1 (`up_max_s * 1000` or `down_max_s * 1000`,
    /// bounded by `TRAVEL_MAX_S * 1000` = 120 000 ms).
    pub fn max_continuous_energized_ms(&self, dir: Direction) -> u64 {
        let secs = match dir {
            Direction::Up => self.cfg.up_max_s,
            Direction::Down => self.cfg.down_max_s,
        };
        u64::from(secs) * 1000
    }

    pub fn outputs(&self) -> RelayOutputs {
        match self.state {
            MotionState::Idle => RelayOutputs {
                power: false,
                direction: false,
            },
            MotionState::SettlingDir | MotionState::Stopping | MotionState::ReversingWait => {
                RelayOutputs {
                    power: false,
                    direction: self.latched_dir_level,
                }
            }
            MotionState::MovingUp | MotionState::MovingDown => RelayOutputs {
                power: true,
                direction: self.latched_dir_level,
            },
        }
    }

    fn current_moving_dir(&self) -> Option<Direction> {
        match self.state {
            MotionState::MovingUp => Some(Direction::Up),
            MotionState::MovingDown => Some(Direction::Down),
            _ => None,
        }
    }

    fn effective_deadline_ms(&self) -> u64 {
        if let Some(dir) = self.current_moving_dir() {
            let start = self.energized_since_ms.unwrap_or(self.state_entered_ms);
            let ceiling = start.saturating_add(self.max_continuous_energized_ms(dir));
            self.active_deadline_ms.min(ceiling)
        } else {
            0
        }
    }

    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        if !self.is_moving() {
            return 0;
        }
        self.effective_deadline_ms().saturating_sub(now_ms)
    }

    fn in_power_off_settle(&self, now_ms: u64) -> bool {
        self.last_power_off_ms
            .is_some_and(|off_ms| now_ms.saturating_sub(off_ms) < RELAY_SETTLE_MS)
    }

    fn in_reverse_guard_window(&self, now_ms: u64) -> bool {
        self.last_power_off_ms
            .is_some_and(|off_ms| now_ms.saturating_sub(off_ms) < REVERSE_GUARD_MS)
    }

    fn dir_level(&self, dir: Direction) -> bool {
        let base = matches!(dir, Direction::Down);
        if self.cfg.invert_dir {
            !base
        } else {
            base
        }
    }

    pub fn apply(&mut self, cmd: Command, now_ms: u64) -> MotionEvent {
        match cmd {
            Command::Stop => self.stop_internal(now_ms, MotionEvent::Stopped),
            Command::Up => self.move_internal(
                Direction::Up,
                u64::from(self.cfg.up_max_s) * 1000,
                false,
                now_ms,
            ),
            Command::Down => self.move_internal(
                Direction::Down,
                u64::from(self.cfg.down_max_s) * 1000,
                false,
                now_ms,
            ),
            Command::JogUp => {
                self.move_internal(Direction::Up, u64::from(self.cfg.jog_ms), true, now_ms)
            }
            Command::JogDown => {
                self.move_internal(Direction::Down, u64::from(self.cfg.jog_ms), true, now_ms)
            }
        }
    }

    fn record_power_off(&mut self, now_ms: u64) {
        if self.is_moving() {
            self.last_power_off_ms = Some(now_ms);
            self.energized_since_ms = None;
        }
    }

    fn stop_internal(&mut self, now_ms: u64, event: MotionEvent) -> MotionEvent {
        self.record_power_off(now_ms);
        self.target_dir = None;
        self.active_duration_ms = 0;
        self.active_deadline_ms = 0;
        self.active_is_jog = false;

        if self.in_power_off_settle(now_ms) {
            // Keep Relay 2 direction latched until >= 100 ms after Relay 1 dropped.
            self.state = MotionState::Stopping;
            self.state_entered_ms = now_ms;
        } else {
            self.latched_dir_level = false;
            self.state = MotionState::Idle;
            self.state_entered_ms = now_ms;
        }
        event
    }

    fn move_internal(
        &mut self,
        dir: Direction,
        duration_ms: u64,
        is_jog: bool,
        now_ms: u64,
    ) -> MotionEvent {
        // Already energized in the same direction: update deadline, but NEVER reset
        // `energized_since_ms` or extend past `max_continuous_energized_ms(dir)`.
        if self.current_moving_dir() == Some(dir) {
            let start = self.energized_since_ms.unwrap_or(self.state_entered_ms);
            let ceiling = start.saturating_add(self.max_continuous_energized_ms(dir));
            self.active_duration_ms = duration_ms;
            self.active_deadline_ms = now_ms.saturating_add(duration_ms).min(ceiling);
            self.active_is_jog = is_jog;
            return Self::started_event(dir, is_jog);
        }

        let reversing_from_active = self.current_moving_dir().is_some_and(|cur| cur != dir);
        let reversing_from_recent = self.in_reverse_guard_window(now_ms)
            && self.last_motion_dir.is_some_and(|prev| prev != dir);

        self.target_dir = Some(dir);
        self.active_duration_ms = duration_ms;
        self.active_is_jog = is_jog;

        if reversing_from_active || reversing_from_recent {
            // Drop power first while keeping `latched_dir_level` intact for >= 100 ms.
            self.record_power_off(now_ms);
            self.active_deadline_ms = 0;
            self.state = MotionState::ReversingWait;
            self.state_entered_ms = now_ms;
            return MotionEvent::ReversingGuard;
        }

        if self.in_power_off_settle(now_ms) {
            // Power dropped less than 100 ms ago (e.g. STOP + same-direction command
            // in the same tick). Hold `latched_dir_level` in `Stopping` until the
            // 100 ms power-off settle finishes, then enter `SettlingDir`.
            self.state = MotionState::Stopping;
            self.state_entered_ms = now_ms;
            return MotionEvent::None;
        }

        self.latched_dir_level = self.dir_level(dir);
        self.state = MotionState::SettlingDir;
        self.state_entered_ms = now_ms;
        MotionEvent::None
    }

    pub fn tick(&mut self, now_ms: u64) -> MotionEvent {
        match self.state {
            MotionState::Idle => MotionEvent::None,
            MotionState::ReversingWait => {
                let off_ms = self.last_power_off_ms.unwrap_or(self.state_entered_ms);
                let since_off = now_ms.saturating_sub(off_ms);

                // Phase 1 -> Phase 2: once power has been OFF for >= 100 ms, safely
                // relax the old direction coil while waiting out the 1000 ms guard.
                if since_off >= RELAY_SETTLE_MS {
                    self.latched_dir_level = false;
                }

                if since_off >= REVERSE_GUARD_MS {
                    if let Some(dir) = self.target_dir {
                        self.latched_dir_level = self.dir_level(dir);
                        self.state = MotionState::SettlingDir;
                        self.state_entered_ms = now_ms;
                    } else {
                        self.latched_dir_level = false;
                        self.state = MotionState::Idle;
                        self.state_entered_ms = now_ms;
                    }
                }
                MotionEvent::None
            }
            MotionState::SettlingDir => {
                let elapsed = now_ms.saturating_sub(self.state_entered_ms);
                if elapsed >= RELAY_SETTLE_MS {
                    match self.target_dir {
                        Some(dir) => {
                            let ceiling =
                                now_ms.saturating_add(self.max_continuous_energized_ms(dir));
                            self.energized_since_ms = Some(now_ms);
                            self.last_motion_dir = Some(dir);
                            self.active_deadline_ms =
                                now_ms.saturating_add(self.active_duration_ms).min(ceiling);
                            self.state = match dir {
                                Direction::Up => MotionState::MovingUp,
                                Direction::Down => MotionState::MovingDown,
                            };
                            self.state_entered_ms = now_ms;
                            return Self::started_event(dir, self.active_is_jog);
                        }
                        None => {
                            self.latched_dir_level = false;
                            self.state = MotionState::Idle;
                            self.state_entered_ms = now_ms;
                        }
                    }
                }
                MotionEvent::None
            }
            MotionState::MovingUp | MotionState::MovingDown => {
                let dir = self.current_moving_dir().unwrap();
                let start = self.energized_since_ms.unwrap_or(self.state_entered_ms);
                let ceiling = start.saturating_add(self.max_continuous_energized_ms(dir));
                let deadline = self.active_deadline_ms.min(ceiling);
                if now_ms >= deadline {
                    let ev = if self.active_is_jog && now_ms < ceiling {
                        MotionEvent::JogDone
                    } else {
                        match dir {
                            Direction::Up => MotionEvent::TimeoutUp,
                            Direction::Down => MotionEvent::TimeoutDown,
                        }
                    };
                    return self.stop_internal(now_ms, ev);
                }
                MotionEvent::None
            }
            MotionState::Stopping => {
                let off_ms = self.last_power_off_ms.unwrap_or(self.state_entered_ms);
                if now_ms.saturating_sub(off_ms) >= RELAY_SETTLE_MS {
                    if let Some(dir) = self.target_dir {
                        self.latched_dir_level = self.dir_level(dir);
                        self.state = MotionState::SettlingDir;
                        self.state_entered_ms = now_ms;
                    } else {
                        self.latched_dir_level = false;
                        self.state = MotionState::Idle;
                        self.state_entered_ms = now_ms;
                    }
                }
                MotionEvent::None
            }
        }
    }

    const fn started_event(dir: Direction, is_jog: bool) -> MotionEvent {
        match (dir, is_jog) {
            (Direction::Up, false) => MotionEvent::StartedUp,
            (Direction::Down, false) => MotionEvent::StartedDown,
            (Direction::Up, true) => MotionEvent::StartedJogUp,
            (Direction::Down, true) => MotionEvent::StartedJogDown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_relays_are_low_and_idle() {
        let mc = MotionController::new(TimingConfig::default());
        assert_eq!(mc.state(), MotionState::Idle);
        assert_eq!(
            mc.outputs(),
            RelayOutputs {
                power: false,
                direction: false
            }
        );
    }

    #[test]
    fn up_and_down_enforce_100ms_settle_before_power() {
        let mut mc = MotionController::new(TimingConfig {
            up_max_s: 10,
            down_max_s: 12,
            jog_ms: 500,
            invert_dir: false,
        });

        assert_eq!(mc.apply(Command::Down, 1000), MotionEvent::None);
        assert_eq!(mc.state(), MotionState::SettlingDir);
        assert_eq!(
            mc.outputs(),
            RelayOutputs {
                power: false,
                direction: true
            }
        );

        assert_eq!(mc.tick(1099), MotionEvent::None);
        assert!(!mc.outputs().power);

        assert_eq!(mc.tick(1100), MotionEvent::StartedDown);
        assert_eq!(mc.state(), MotionState::MovingDown);
        assert_eq!(
            mc.outputs(),
            RelayOutputs {
                power: true,
                direction: true
            }
        );
        assert_eq!(mc.remaining_ms(1100), 12_000);
    }

    /// Strict safety-invariant observer that wraps `MotionController` and asserts
    /// hardware interlock rules on every single `apply()` and `tick()` step:
    /// 1. `power` and `direction` NEVER change at the same timestamp.
    /// 2. `direction` NEVER changes while `power` is `true`.
    /// 3. At least `RELAY_SETTLE_MS` (100 ms) with `power == false` elapses before
    ///    any `direction` change.
    /// 4. At least `RELAY_SETTLE_MS` (100 ms) elapses after any `direction` change
    ///    before `power` turns `true`.
    /// 5. Opposite-direction power-on waits at least `REVERSE_GUARD_MS + RELAY_SETTLE_MS`
    ///    (1100 ms) after `power` went `false`.
    /// 6. Continuous `power == true` duration never exceeds `max_continuous_energized_ms(dir)`.
    struct SafetyHarness {
        mc: MotionController,
        now_ms: u64,
        prev_out: RelayOutputs,
        last_power_off_ms: Option<u64>,
        last_dir_change_ms: Option<u64>,
        current_power_on_ms: Option<u64>,
        current_dir: Option<Direction>,
        last_energized_dir: Option<Direction>,
    }

    impl SafetyHarness {
        fn new(cfg: TimingConfig) -> Self {
            let mc = MotionController::new(cfg);
            let prev_out = mc.outputs();
            Self {
                mc,
                now_ms: 0,
                prev_out,
                last_power_off_ms: None,
                last_dir_change_ms: None,
                current_power_on_ms: None,
                current_dir: None,
                last_energized_dir: None,
            }
        }

        fn check(&mut self, t: u64) {
            assert!(t >= self.now_ms, "non-monotonic test clock");
            self.now_ms = t;
            let cur = self.mc.outputs();
            let prev = self.prev_out;

            let power_changed = cur.power != prev.power;
            let dir_changed = cur.direction != prev.direction;

            assert!(
                !(power_changed && dir_changed),
                "simultaneous power+direction change at t={t}: {prev:?} -> {cur:?}"
            );

            if dir_changed {
                assert!(
                    !prev.power && !cur.power,
                    "direction changed while power was ON at t={t}: {prev:?} -> {cur:?}"
                );
                if let Some(off_t) = self.last_power_off_ms {
                    assert!(
                        t - off_t >= RELAY_SETTLE_MS,
                        "direction changed only {} ms after power-off at t={t} (min {RELAY_SETTLE_MS} ms)",
                        t - off_t
                    );
                }
                self.last_dir_change_ms = Some(t);
            }

            if prev.power && !cur.power {
                self.last_power_off_ms = Some(t);
                self.current_power_on_ms = None;
                self.current_dir = None;
            }

            if !prev.power && cur.power {
                if let Some(dir_t) = self.last_dir_change_ms {
                    assert!(
                        t - dir_t >= RELAY_SETTLE_MS,
                        "power energized only {} ms after direction change at t={t} (min {RELAY_SETTLE_MS} ms)",
                        t - dir_t
                    );
                }
                let dir = match self.mc.state() {
                    MotionState::MovingUp => Direction::Up,
                    MotionState::MovingDown => Direction::Down,
                    other => panic!("power=true in non-moving state {other:?} at t={t}"),
                };
                if let Some(prev_dir) = self.last_energized_dir {
                    if prev_dir != dir {
                        let off_t = self
                            .last_power_off_ms
                            .expect("opposite direction without recorded power-off");
                        let min_dead = REVERSE_GUARD_MS + RELAY_SETTLE_MS;
                        assert!(
                            t - off_t >= min_dead,
                            "opposite direction energized only {} ms after power-off at t={t} (min {min_dead} ms)",
                            t - off_t
                        );
                    }
                }
                self.current_power_on_ms = Some(t);
                self.current_dir = Some(dir);
                self.last_energized_dir = Some(dir);
            }

            if cur.power {
                let on_t = self.current_power_on_ms.unwrap();
                let dir = self.current_dir.unwrap();
                let max_ms = self.mc.max_continuous_energized_ms(dir);
                assert!(
                    t - on_t <= max_ms,
                    "power continuously energized for {} ms at t={t}, exceeding max {max_ms} ms",
                    t - on_t
                );
            }

            self.prev_out = cur;
        }

        fn apply(&mut self, cmd: Command, t: u64) -> MotionEvent {
            let ev = self.mc.apply(cmd, t);
            self.check(t);
            ev
        }

        fn step_to(&mut self, target_t: u64, step_ms: u64) -> Vec<(u64, MotionEvent)> {
            let mut evs = Vec::new();
            let mut t = self.now_ms;
            while t < target_t {
                t = (t + step_ms).min(target_t);
                let ev = self.mc.tick(t);
                self.check(t);
                if ev != MotionEvent::None {
                    evs.push((t, ev));
                }
            }
            evs
        }
    }

    #[test]
    fn invert_direction_swaps_relay2_polarity() {
        let mut h = SafetyHarness::new(TimingConfig {
            invert_dir: true,
            ..TimingConfig::default()
        });
        h.apply(Command::Up, 0);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: true
            }
        );
        h.step_to(100, 10);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: true,
                direction: true
            }
        );

        h.apply(Command::Stop, 200);
        // After 1000 ms reversal guard elapses (t=1200), Down enters SettlingDir with direction=false.
        h.step_to(1200, 10);
        h.apply(Command::Down, 1200);
        assert_eq!(h.mc.state(), MotionState::SettlingDir);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: false
            }
        );
        h.step_to(1300, 10);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: true,
                direction: false
            }
        );
    }

    #[test]
    fn direct_reversal_holds_direction_100ms_after_power_off_then_enforces_guard() {
        for invert_dir in [false, true] {
            let mut h = SafetyHarness::new(TimingConfig {
                invert_dir,
                ..TimingConfig::default()
            });
            // Start moving Down (direction=true when !invert_dir)
            h.apply(Command::Down, 0);
            h.step_to(100, 10);
            assert_eq!(h.mc.state(), MotionState::MovingDown);
            let dir_while_down = h.mc.outputs().direction;

            // Direct reversal at t=500: ONLY power drops; direction stays latched!
            assert_eq!(h.apply(Command::Up, 500), MotionEvent::ReversingGuard);
            assert_eq!(h.mc.state(), MotionState::ReversingWait);
            assert_eq!(
                h.mc.outputs(),
                RelayOutputs {
                    power: false,
                    direction: dir_while_down
                }
            );

            // At t=590 (90 ms after power off), direction MUST still be latched
            h.step_to(590, 10);
            assert_eq!(h.mc.outputs().direction, dir_while_down);

            // At t=600 (100 ms after power off), direction relaxes to false
            h.step_to(600, 10);
            assert_eq!(
                h.mc.outputs(),
                RelayOutputs {
                    power: false,
                    direction: false
                }
            );

            // Still waiting until t=1500 (1000 ms after power off)
            h.step_to(1490, 10);
            assert_eq!(h.mc.state(), MotionState::ReversingWait);
            assert!(!h.mc.outputs().power);

            // At t=1500, direction latches for Up and enters SettlingDir
            h.step_to(1500, 10);
            assert_eq!(h.mc.state(), MotionState::SettlingDir);
            assert!(!h.mc.outputs().power);

            // At t=1600 (1000 ms guard + 100 ms settle), power energizes Up
            let evs = h.step_to(1600, 10);
            assert!(evs.contains(&(1600, MotionEvent::StartedUp)));
            assert_eq!(h.mc.state(), MotionState::MovingUp);
            assert!(h.mc.outputs().power);
        }
    }

    #[test]
    fn stop_plus_opposite_command_same_tick_and_in_window_cannot_bypass_1s_guard() {
        // Case 1: STOP + opposite command processed at the exact same timestamp (t=500)
        let mut h = SafetyHarness::new(TimingConfig::default());
        h.apply(Command::Down, 0);
        h.step_to(100, 10);
        assert_eq!(h.mc.state(), MotionState::MovingDown);

        assert_eq!(h.apply(Command::Stop, 500), MotionEvent::Stopped);
        assert_eq!(h.apply(Command::Up, 500), MotionEvent::ReversingGuard);
        assert_eq!(h.mc.state(), MotionState::ReversingWait);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: true
            }
        );

        // Must NOT energize after 100 ms (t=600) or 1000 ms (t=1500)
        h.step_to(1590, 10);
        assert!(!h.mc.outputs().power);
        let evs = h.step_to(1600, 10);
        assert!(evs.contains(&(1600, MotionEvent::StartedUp)));
        assert_eq!(h.mc.state(), MotionState::MovingUp);

        // Case 2: STOP at t=2000, wait into Idle at t=2200, then opposite command at t=2300
        h.apply(Command::Stop, 2000);
        h.step_to(2200, 10);
        assert_eq!(h.mc.state(), MotionState::Idle);
        assert_eq!(h.apply(Command::Down, 2300), MotionEvent::ReversingGuard);
        assert_eq!(h.mc.state(), MotionState::ReversingWait);
        // Guard expires at 2000 + 1000 = 3000; power energizes at 3100
        h.step_to(3090, 10);
        assert!(!h.mc.outputs().power);
        let evs2 = h.step_to(3100, 10);
        assert!(evs2.contains(&(3100, MotionEvent::StartedDown)));
    }

    #[test]
    fn stop_during_reversing_wait_within_100ms_preserves_direction_settle() {
        let mut h = SafetyHarness::new(TimingConfig::default());
        h.apply(Command::Down, 0);
        h.step_to(100, 10);
        h.apply(Command::Up, 500); // ReversingWait, power off at 500, dir=true
        h.step_to(520, 10);
        assert_eq!(h.apply(Command::Stop, 520), MotionEvent::Stopped);
        // Must stay in Stopping with direction=true until t=600
        assert_eq!(h.mc.state(), MotionState::Stopping);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: true
            }
        );
        h.step_to(600, 10);
        assert_eq!(h.mc.state(), MotionState::Idle);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: false
            }
        );
    }

    #[test]
    fn repeated_same_direction_commands_never_exceed_max_continuous_energized_time() {
        let mut h = SafetyHarness::new(TimingConfig {
            up_max_s: 5,
            down_max_s: 5,
            jog_ms: 600,
            invert_dir: false,
        });

        // Start Up at t=0 -> power turns on at t=100; hard ceiling is t=5100 (5000 ms).
        h.apply(Command::Up, 0);
        h.step_to(100, 20);
        assert!(h.mc.outputs().power);

        // Spam Up every 2000 ms (previously kept power on past 12 s!)
        h.step_to(2000, 20);
        h.apply(Command::Up, 2000);
        h.step_to(4000, 20);
        h.apply(Command::Up, 4000);
        h.step_to(5000, 20);
        h.apply(Command::Up, 5000);
        assert_eq!(h.mc.remaining_ms(5000), 100);

        let evs = h.step_to(5100, 20);
        assert!(evs.contains(&(5100, MotionEvent::TimeoutUp)));
        assert!(!h.mc.outputs().power);

        // Wait into Idle, then spam JogDown every 300 ms — must also cut off at 5000 ms continuous!
        h.step_to(7000, 20);
        h.apply(Command::JogDown, 7000);
        h.step_to(7100, 20); // power ON at t=7100 -> hard ceiling is t=12100
        assert!(h.mc.outputs().power);

        let mut timed_out_at = None;
        for step_t in (7400..=13000).step_by(300) {
            let evs = h.step_to(step_t, 20);
            for (et, ev) in evs {
                if ev == MotionEvent::TimeoutDown {
                    timed_out_at = Some(et);
                }
            }
            if timed_out_at.is_some() {
                break;
            }
            h.apply(Command::JogDown, step_t);
        }
        assert_eq!(timed_out_at, Some(12100));
        assert!(!h.mc.outputs().power);
    }

    #[test]
    fn stop_plus_same_direction_with_config_invert_still_respects_100ms_settle() {
        let mut h = SafetyHarness::new(TimingConfig::default());
        h.apply(Command::Down, 0);
        h.step_to(100, 10); // power=true, dir=true
        h.apply(Command::Stop, 500); // power=false, dir=true
        h.mc.update_config(TimingConfig {
            invert_dir: true,
            ..h.mc.config()
        });
        // Same-direction Down in same tick while invert_dir flipped desired relay level
        h.apply(Command::Down, 500);
        assert_eq!(h.mc.state(), MotionState::Stopping);
        assert_eq!(h.mc.outputs().direction, true);
        h.step_to(600, 10);
        assert_eq!(h.mc.state(), MotionState::SettlingDir);
        assert_eq!(h.mc.outputs().direction, false);
        h.step_to(700, 10);
        assert_eq!(h.mc.state(), MotionState::MovingDown);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: true,
                direction: false
            }
        );
    }

    #[test]
    fn reversal_enforces_1000ms_guard_then_100ms_settle() {
        let mut h = SafetyHarness::new(TimingConfig::default());
        h.apply(Command::Up, 0);
        h.step_to(100, 10);
        assert_eq!(h.mc.state(), MotionState::MovingUp);

        assert_eq!(h.apply(Command::Down, 500), MotionEvent::ReversingGuard);
        assert_eq!(h.mc.state(), MotionState::ReversingWait);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: false
            }
        );

        h.step_to(1490, 10);
        assert_eq!(h.mc.state(), MotionState::ReversingWait);

        h.step_to(1500, 10);
        assert_eq!(h.mc.state(), MotionState::SettlingDir);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: false,
                direction: true
            }
        );

        let evs = h.step_to(1600, 10);
        assert!(evs.contains(&(1600, MotionEvent::StartedDown)));
        assert_eq!(h.mc.state(), MotionState::MovingDown);
        assert_eq!(
            h.mc.outputs(),
            RelayOutputs {
                power: true,
                direction: true
            }
        );
    }

    #[test]
    fn emergency_stop_cancels_any_state_immediately() {
        let mut mc = MotionController::new(TimingConfig::default());
        mc.apply(Command::Up, 0);
        mc.tick(100);
        mc.apply(Command::Down, 200); // ReversingWait
        assert_eq!(mc.apply(Command::Stop, 300), MotionEvent::Stopped);
        assert_eq!(mc.state(), MotionState::Idle);
        assert_eq!(
            mc.outputs(),
            RelayOutputs {
                power: false,
                direction: false
            }
        );
        // Advancing past old guard time must not restart motion
        assert_eq!(mc.tick(5000), MotionEvent::None);
        assert_eq!(mc.state(), MotionState::Idle);
    }

    #[test]
    fn directional_timeouts_and_jog_auto_stop() {
        let mut mc = MotionController::new(TimingConfig {
            up_max_s: 5,
            down_max_s: 7,
            jog_ms: 400,
            invert_dir: false,
        });

        // Full up -> TimeoutUp after 5000 ms
        mc.apply(Command::Up, 0);
        mc.tick(100);
        assert_eq!(mc.tick(5099), MotionEvent::None);
        assert_eq!(mc.tick(5100), MotionEvent::TimeoutUp);
        assert!(!mc.outputs().power);
        mc.tick(5200);
        assert_eq!(mc.state(), MotionState::Idle);

        // Jog down after the 1000 ms reversal guard elapses (5100 + 1000 = 6100) -> JogDone after 400 ms
        mc.apply(Command::JogDown, 6100);
        assert_eq!(mc.tick(6200), MotionEvent::StartedJogDown);
        assert_eq!(mc.tick(6600), MotionEvent::JogDone);
        assert!(!mc.outputs().power);
        mc.tick(6700);
        assert_eq!(mc.state(), MotionState::Idle);
    }

    #[test]
    fn config_bounds_clamped_and_direction_never_flips_under_power() {
        let mut mc = MotionController::new(TimingConfig {
            up_max_s: 1,
            down_max_s: 999,
            jog_ms: 10,
            invert_dir: false,
        });
        assert_eq!(mc.config().up_max_s, TRAVEL_MIN_S);
        assert_eq!(mc.config().down_max_s, TRAVEL_MAX_S);
        assert_eq!(mc.config().jog_ms, JOG_MIN_MS);

        // Toggle invert_dir while power is energized: direction relay must stay latched
        mc.apply(Command::Down, 0);
        mc.tick(100);
        let before = mc.outputs();
        assert!(before.power);
        mc.update_config(TimingConfig {
            invert_dir: true,
            ..mc.config()
        });
        assert_eq!(mc.outputs(), before);
    }

    #[test]
    fn command_parser_handles_canonical_and_aliases() {
        assert_eq!(Command::parse("  UP "), Some(Command::Up));
        assert_eq!(Command::parse("fwd"), Some(Command::Up));
        assert_eq!(Command::parse("Down"), Some(Command::Down));
        assert_eq!(Command::parse("rev"), Some(Command::Down));
        assert_eq!(Command::parse("off"), Some(Command::Stop));
        assert_eq!(Command::parse("jog_up"), Some(Command::JogUp));
        assert_eq!(Command::parse("jog-down"), Some(Command::JogDown));
        assert_eq!(Command::parse("explode"), None);
    }

    #[test]
    fn constant_time_eq_verifies_exact_and_mismatched_secrets() {
        assert!(constant_time_eq(b"admin:start", b"admin:start"));
        assert!(!constant_time_eq(b"admin:start", b"admin:starr"));
        assert!(!constant_time_eq(b"admin:start", b"admin:star"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn ap_pass_validation_enforces_wpa2_bounds() {
        assert!(!is_valid_ap_pass(""));
        assert!(!is_valid_ap_pass("1234567"));
        assert!(is_valid_ap_pass("12345678"));
        assert!(is_valid_ap_pass("motor-setup"));
        assert!(is_valid_ap_pass(&"A".repeat(63)));
        assert!(!is_valid_ap_pass(&"A".repeat(64)));
        assert!(!is_valid_ap_pass("bad\npassphrase"));
    }

    #[test]
    fn mdns_matches_host_and_http_service_queries_and_builds_valid_packets() {
        fn build_query(labels: &[&str], qtype: u16, qclass: u16) -> Vec<u8> {
            let mut pkt = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            for l in labels {
                pkt.push(l.len() as u8);
                pkt.extend_from_slice(l.as_bytes());
            }
            pkt.push(0);
            pkt.extend_from_slice(&qtype.to_be_bytes());
            pkt.extend_from_slice(&qclass.to_be_bytes());
            pkt
        }

        let q_host = build_query(&["Projector-Screen", "local"], 1, 1);
        assert_eq!(
            mdns::match_query(&q_host, "projector-screen"),
            Some(mdns::MdnsMatch::HostA { unicast: false })
        );

        let q_unicast = build_query(&["projector-screen", "local"], 1, 0x8001);
        assert_eq!(
            mdns::match_query(&q_unicast, "projector-screen"),
            Some(mdns::MdnsMatch::HostA { unicast: true })
        );

        let q_other = build_query(&["other-host", "local"], 1, 1);
        assert_eq!(mdns::match_query(&q_other, "projector-screen"), None);

        let q_ptr = build_query(&["_http", "_tcp", "local"], 12, 1);
        assert_eq!(
            mdns::match_query(&q_ptr, "projector-screen"),
            Some(mdns::MdnsMatch::HttpService { unicast: false })
        );

        let mut buf = [0u8; 512];
        let a_len = mdns::build_a_response("projector-screen", [10, 251, 2, 112], 120, &mut buf);
        assert!(a_len > 28);
        assert_eq!(&buf[2..4], &[0x84, 0x00]); // QR=1, AA=1
        assert_eq!(&buf[6..8], &[0x00, 0x01]); // ANCOUNT=1
        assert_eq!(&buf[a_len - 4..a_len], &[10, 251, 2, 112]);
        // Response packets must never match as queries (QR=1)
        assert_eq!(mdns::match_query(&buf[..a_len], "projector-screen"), None);

        let svc_len =
            mdns::build_service_response("projector-screen", 80, [10, 251, 2, 112], 120, &mut buf);
        assert!(svc_len > 90);
        assert_eq!(&buf[6..8], &[0x00, 0x04]); // PTR + SRV + TXT + A
        assert_eq!(&buf[svc_len - 4..svc_len], &[10, 251, 2, 112]);
    }
}
