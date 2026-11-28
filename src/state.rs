//! Per-user scheduling state: when the next weekly check is due and how long it
//! stays quiet. Lives in `$XDG_STATE_HOME/steam-maintenance/`.

use crate::util::{atomic_write, home_dir, now};
use anyhow::{anyhow, Context, Result};
use chrono::{Datelike, Duration, Local, NaiveTime, TimeZone, Weekday};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const DIR: &str = "steam-maintenance";
const STATE_FILE: &str = "state.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Unix time after which the weekly check may prompt. 0 = due now.
    pub next_due: u64,
    /// Unix time the check last handed a prompt to the plugin.
    pub last_prompt: u64,
    /// Unix time before which the check stays quiet regardless of `next_due`.
    pub snooze_until: u64,
}

pub fn state_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".local/state")))?;
    Some(base.join(DIR))
}

impl State {
    pub fn load() -> State {
        state_dir()
            .and_then(|d| fs::read(d.join(STATE_FILE)).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let dir = state_dir().ok_or_else(|| anyhow!("no home or XDG_STATE_HOME"))?;
        atomic_write(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(self)?)
    }

    /// Mark this round handled: the next prompt waits for the next due slot.
    pub fn roll_due(&mut self, spec: &str) -> Result<()> {
        self.next_due = next_due_after(now(), spec)?;
        Ok(())
    }
}

/// Whether a scheduled prompt still offers Later, and whether pressing it warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LaterPolicy {
    pub show: bool,
    pub warn: bool,
}

/// Later is offered while the machine is at most `max` weekly rounds behind, and
/// the last such round warns that the next one installs on its own. A prompt
/// before the first round has passed counts as the first.
pub fn later_policy(rounds_behind: u32, max: u32) -> LaterPolicy {
    let round = rounds_behind.max(1);
    LaterPolicy {
        show: round <= max,
        warn: round == max,
    }
}

/// Weekly due slots in `(since, now]`, counted no further than `cap`.
pub fn rounds_since(since: u64, now: u64, spec: &str, cap: u32) -> Result<u32> {
    let mut rounds = 0;
    let mut slot = since;
    while rounds < cap {
        slot = next_due_after(slot, spec)?;
        if slot > now {
            break;
        }
        rounds += 1;
    }
    Ok(rounds)
}

/// Parse `Day HH:MM` (local time) and return the first such instant strictly after `after`.
pub fn next_due_after(after: u64, spec: &str) -> Result<u64> {
    let (day, time) = spec
        .split_once(' ')
        .with_context(|| format!("check spec {spec:?} is not `Day HH:MM`"))?;
    let weekday: Weekday = day
        .parse()
        .map_err(|_| anyhow!("bad weekday {day:?} in check spec"))?;
    let time = NaiveTime::parse_from_str(time, "%H:%M")
        .with_context(|| format!("bad time {time:?} in check spec"))?;
    let after_local = Local
        .timestamp_opt(after as i64, 0)
        .single()
        .context("timestamp out of range")?;
    let mut date = after_local.date_naive();
    for _ in 0..8 {
        if date.weekday() == weekday {
            if let Some(candidate) = Local.from_local_datetime(&date.and_time(time)).earliest() {
                if candidate > after_local {
                    return Ok(candidate.timestamp() as u64);
                }
            }
        }
        date += Duration::days(1);
    }
    Err(anyhow!("no due slot found for {spec:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_is_the_following_sunday_noon() {
        // 2026-11-02 is a Monday.
        let monday = Local.with_ymd_and_hms(2026, 11, 2, 9, 0, 0).unwrap();
        let due = next_due_after(monday.timestamp() as u64, "Sun 12:00").unwrap();
        let due_local = Local.timestamp_opt(due as i64, 0).unwrap();
        assert_eq!(due_local.weekday(), Weekday::Sun);
        assert_eq!(
            due_local.format("%Y-%m-%d %H:%M").to_string(),
            "2026-11-08 12:00"
        );
    }

    #[test]
    fn next_due_skips_a_slot_that_already_passed_today() {
        let sunday_afternoon = Local.with_ymd_and_hms(2026, 11, 8, 13, 0, 0).unwrap();
        let due = next_due_after(sunday_afternoon.timestamp() as u64, "Sun 12:00").unwrap();
        let due_local = Local.timestamp_opt(due as i64, 0).unwrap();
        assert_eq!(
            due_local.format("%Y-%m-%d %H:%M").to_string(),
            "2026-11-15 12:00"
        );
    }

    #[test]
    fn bad_spec_is_an_error() {
        assert!(next_due_after(0, "Someday 12:00").is_err());
        assert!(next_due_after(0, "Sun noon").is_err());
    }

    #[test]
    fn state_defaults_are_due_now() {
        let s: State = serde_json::from_str("{}").unwrap();
        assert_eq!(s.next_due, 0);
        // A field from an older version is ignored.
        let old: State = serde_json::from_str(r#"{"next_due":5,"deferrals":2}"#).unwrap();
        assert_eq!(old.next_due, 5);
    }

    #[test]
    fn later_is_offered_until_the_limit_and_warns_on_the_last_round() {
        let policy = |rounds, max| {
            let p = later_policy(rounds, max);
            (p.show, p.warn)
        };
        assert_eq!(policy(0, 2), (true, false));
        assert_eq!(policy(1, 2), (true, false));
        assert_eq!(policy(2, 2), (true, true));
        assert_eq!(policy(3, 2), (false, false));
        assert_eq!(policy(0, 1), (true, true));
        assert_eq!(policy(0, 0), (false, false));
    }

    #[test]
    fn rounds_count_the_due_slots_since_the_machine_fell_behind() {
        let at = |d, h| {
            Local
                .with_ymd_and_hms(2026, 11, d, h, 0, 0)
                .unwrap()
                .timestamp() as u64
        };
        // 2026-11-04 is a Wednesday; the Sundays after it are the 8th, 15th and 22nd.
        let since = at(4, 9);
        assert_eq!(rounds_since(since, at(7, 9), "Sun 12:00", 3).unwrap(), 0);
        assert_eq!(rounds_since(since, at(8, 12), "Sun 12:00", 3).unwrap(), 1);
        assert_eq!(rounds_since(since, at(15, 13), "Sun 12:00", 3).unwrap(), 2);
        assert_eq!(rounds_since(since, at(22, 13), "Sun 12:00", 3).unwrap(), 3);
        assert_eq!(
            rounds_since(0, at(22, 13), "Sun 12:00", 3).unwrap(),
            3,
            "capped"
        );
        assert!(rounds_since(since, at(8, 12), "Someday", 3).is_err());
    }
}
