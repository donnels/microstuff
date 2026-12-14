use crate::{RelayOutputs, RELAY_SETTLE_MS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayWrite {
    Power(bool),
    Direction(bool),
}

/// Tracks only successful GPIO writes. A failed write makes power uncertain
/// and latches motion inhibition until this guard is recreated at boot.
#[derive(Default)]
pub struct RelayGuard {
    power: bool,
    direction: bool,
    power_off_at: Option<u64>,
    direction_changed_at: Option<u64>,
    faulted: bool,
    power_uncertain: bool,
}

impl RelayGuard {
    pub fn faulted(&self) -> bool {
        self.faulted
    }

    /// `write` returns its completion time on the same millisecond clock.
    pub fn drive<E>(
        &mut self,
        desired: RelayOutputs,
        now_ms: u64,
        mut write: impl FnMut(RelayWrite) -> Result<u64, E>,
    ) -> Result<(), E> {
        let settled = |at: Option<u64>| {
            at.map(|t| now_ms.saturating_sub(t) >= RELAY_SETTLE_MS)
                .unwrap_or(true)
        };
        let action = if self.faulted {
            if self.power || self.power_uncertain {
                Some(RelayWrite::Power(false))
            } else {
                None
            }
        } else if self.power && (!desired.power || desired.direction != self.direction) {
            Some(RelayWrite::Power(false))
        } else if !self.power && desired.direction != self.direction && settled(self.power_off_at) {
            Some(RelayWrite::Direction(desired.direction))
        } else if desired.power
            && !self.power
            && desired.direction == self.direction
            && settled(self.direction_changed_at)
            && settled(self.power_off_at)
        {
            Some(RelayWrite::Power(true))
        } else {
            None
        };

        if let Some(action) = action {
            let completed_at = match write(action) {
                Ok(at) => at,
                Err(err) => {
                    self.faulted = true;
                    self.power_uncertain = true;
                    return Err(err);
                }
            };
            match action {
                RelayWrite::Power(high) => {
                    self.power = high;
                    self.power_uncertain = false;
                    if !high {
                        self.power_off_at = Some(completed_at);
                    }
                }
                RelayWrite::Direction(high) => {
                    self.direction = high;
                    self.direction_changed_at = Some(completed_at);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn outputs(power: bool, direction: bool) -> RelayOutputs {
        RelayOutputs { power, direction }
    }

    #[test]
    fn separates_power_off_direction_and_power_on() {
        let mut guard = RelayGuard::default();
        let mut writes = Vec::new();
        for (time, power, direction) in [
            (0, true, false),
            (20, false, true),
            (129, false, true),
            (130, false, true),
            (239, true, true),
            (240, true, true),
        ] {
            guard
                .drive(outputs(power, direction), time, |w| {
                    writes.push((time, w));
                    Ok::<_, ()>(time + 10)
                })
                .unwrap();
        }
        assert_eq!(
            writes,
            [
                (0, RelayWrite::Power(true)),
                (20, RelayWrite::Power(false)),
                (130, RelayWrite::Direction(true)),
                (240, RelayWrite::Power(true)),
            ]
        );
    }

    #[test]
    fn failed_power_off_never_allows_direction_change() {
        let mut guard = RelayGuard::default();
        guard
            .drive(outputs(true, false), 0, |_| Ok::<_, ()>(0))
            .unwrap();
        assert!(guard.drive(outputs(false, true), 20, |_| Err(())).is_err());
        let mut writes = Vec::new();
        for time in [120, 220, 1000] {
            guard
                .drive(outputs(true, true), time, |w| {
                    writes.push(w);
                    Ok::<_, ()>(time)
                })
                .unwrap();
        }
        assert!(guard.faulted());
        assert_eq!(writes, [RelayWrite::Power(false)]);
    }

    #[test]
    fn failed_direction_or_power_on_forces_power_off_and_latches() {
        for desired in [outputs(false, true), outputs(true, false)] {
            let mut guard = RelayGuard::default();
            assert!(guard.drive(desired, 0, |_| Err(())).is_err());
            assert!(guard.faulted());
            assert!(!guard.power);
            assert!(!guard.direction);
            let mut writes = Vec::new();
            for time in [0, 100, 200] {
                guard
                    .drive(outputs(true, true), time, |w| {
                        writes.push(w);
                        Ok::<_, ()>(time)
                    })
                    .unwrap();
            }
            assert_eq!(writes, [RelayWrite::Power(false)]);
        }
    }

    #[test]
    fn keeps_retrying_uncertain_power_off_without_updating_shadow() {
        let mut guard = RelayGuard::default();
        guard
            .drive(outputs(true, false), 0, |_| Ok::<_, ()>(0))
            .unwrap();
        for time in [20, 40, 60] {
            assert!(guard
                .drive(outputs(false, true), time, |w| {
                    assert_eq!(w, RelayWrite::Power(false));
                    Err(())
                })
                .is_err());
            assert!(guard.power);
            assert!(!guard.direction);
        }
    }
}
