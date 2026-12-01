//! Local, zero-telemetry eligibility logic for the "Star on GitHub" prompt.
//!
//! Tracks only the first launch timestamp, total launch count, and whether the
//! user has starred, snoozed, or permanently dismissed the prompt.

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Minimum number of days since first launch before showing the prompt.
pub const MIN_DAYS_INSTALLED: u64 = 7;

/// Minimum seconds elapsed since first launch (`MIN_DAYS_INSTALLED` days).
pub const MIN_AGE_SECS: u64 = MIN_DAYS_INSTALLED * 86_400;

/// Minimum number of app launches before showing the prompt.
pub const MIN_LAUNCHES: u32 = 4;

/// Days to wait before showing the prompt again after "Later".
pub const SNOOZE_DAYS: u64 = 14;

/// Seconds to wait before showing the prompt again after "Later".
pub const SNOOZE_SECS: u64 = SNOOZE_DAYS * 86_400;

/// Maximum number of snoozes before automatically stopping future prompts.
pub const MAX_SNOOZES: u32 = 2;

/// Environment variable to force-show the prompt for manual UI testing.
pub const FORCE_ENV_VAR: &str = "CS_FORCE_STAR_PROMPT";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarPromptStatus {
    #[default]
    Pending,
    Starred,
    Dismissed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarPromptState {
    pub status: StarPromptStatus,
    pub first_seen_secs: u64,
    pub launch_count: u32,
    pub snooze_until_secs: u64,
    pub snooze_count: u32,
}

/// Returns the current wall-clock Unix timestamp in seconds.
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Returns `true` when `CS_FORCE_STAR_PROMPT` is set to a truthy value.
pub fn is_forced() -> bool {
    env::var(FORCE_ENV_VAR).ok().is_some_and(|val| {
        let trimmed = val.trim();
        trimmed == "1"
            || trimmed.eq_ignore_ascii_case("true")
            || trimmed.eq_ignore_ascii_case("yes")
    })
}

/// Records an app launch if the prompt is still pending.
///
/// Returns `true` when `state` was mutated (and should be persisted). Once the
/// user has starred or permanently dismissed the prompt, this is a no-op and
/// returns `false`.
pub fn record_launch(state: &mut StarPromptState, now_secs: u64) -> bool {
    if state.status != StarPromptStatus::Pending {
        return false;
    }
    if state.first_seen_secs == 0 {
        state.first_seen_secs = now_secs;
    }
    state.launch_count = state.launch_count.saturating_add(1);
    true
}

/// Returns `true` when `state` satisfies all eligibility thresholds at `now_secs`.
pub fn should_show(state: &StarPromptState, now_secs: u64) -> bool {
    if state.status != StarPromptStatus::Pending {
        return false;
    }
    if state.first_seen_secs == 0 || state.launch_count < MIN_LAUNCHES {
        return false;
    }
    if now_secs.saturating_sub(state.first_seen_secs) < MIN_AGE_SECS {
        return false;
    }
    if state.snooze_until_secs > 0 && now_secs < state.snooze_until_secs {
        return false;
    }
    true
}

/// Marks the project as starred so the prompt is never shown again.
pub fn mark_starred(state: &mut StarPromptState) {
    state.status = StarPromptStatus::Starred;
    state.snooze_until_secs = 0;
}

/// Defers the prompt for `SNOOZE_DAYS` days, or permanently dismisses it after
/// `MAX_SNOOZES` reminders.
pub fn mark_snoozed(state: &mut StarPromptState, now_secs: u64) {
    state.snooze_count = state.snooze_count.saturating_add(1);
    if state.snooze_count > MAX_SNOOZES {
        state.status = StarPromptStatus::Dismissed;
        state.snooze_until_secs = 0;
    } else {
        state.snooze_until_secs = now_secs.saturating_add(SNOOZE_SECS);
    }
}

/// Permanently dismisses the prompt so it is never shown again.
pub fn mark_dismissed(state: &mut StarPromptState) {
    state.status = StarPromptStatus::Dismissed;
    state.snooze_until_secs = 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppSettings;

    const DAY: u64 = 86_400;
    const T0: u64 = 1_700_000_000;

    #[test]
    fn fresh_install_waits_for_days_and_launches() {
        let mut state = StarPromptState::default();

        // First launch records first_seen_secs and launch_count = 1.
        assert!(record_launch(&mut state, T0));
        assert_eq!(state.first_seen_secs, T0);
        assert_eq!(state.launch_count, 1);
        assert!(!should_show(&state, T0));

        // 4 launches on day 0 is still too early.
        for _ in 0..3 {
            assert!(record_launch(&mut state, T0 + 3600));
        }
        assert_eq!(state.launch_count, 4);
        assert!(!should_show(&state, T0 + 6 * DAY));

        // At 7 days + 4 launches it becomes eligible.
        assert!(should_show(&state, T0 + 7 * DAY));
    }

    #[test]
    fn requires_minimum_launch_count_even_after_seven_days() {
        let mut state = StarPromptState::default();
        assert!(record_launch(&mut state, T0));
        assert!(record_launch(&mut state, T0 + DAY));
        assert!(record_launch(&mut state, T0 + 2 * DAY));
        assert_eq!(state.launch_count, 3);
        assert!(!should_show(&state, T0 + 30 * DAY));

        assert!(record_launch(&mut state, T0 + 30 * DAY));
        assert!(should_show(&state, T0 + 30 * DAY));
    }

    #[test]
    fn snooze_defers_and_eventually_auto_dismisses() {
        let mut state = StarPromptState {
            status: StarPromptStatus::Pending,
            first_seen_secs: T0,
            launch_count: MIN_LAUNCHES,
            snooze_until_secs: 0,
            snooze_count: 0,
        };
        let t1 = T0 + 7 * DAY;
        assert!(should_show(&state, t1));

        // 1st snooze
        mark_snoozed(&mut state, t1);
        assert_eq!(state.status, StarPromptStatus::Pending);
        assert!(!should_show(&state, t1 + SNOOZE_SECS - 1));
        assert!(should_show(&state, t1 + SNOOZE_SECS));

        // 2nd snooze
        let t2 = t1 + SNOOZE_SECS;
        mark_snoozed(&mut state, t2);
        assert_eq!(state.status, StarPromptStatus::Pending);
        assert!(!should_show(&state, t2 + SNOOZE_SECS - 1));
        assert!(should_show(&state, t2 + SNOOZE_SECS));

        // 3rd snooze exceeds MAX_SNOOZES -> auto-dismissed
        let t3 = t2 + SNOOZE_SECS;
        mark_snoozed(&mut state, t3);
        assert_eq!(state.status, StarPromptStatus::Dismissed);
        assert!(!should_show(&state, t3 + 365 * DAY));
    }

    #[test]
    fn starred_and_dismissed_are_permanent_noops() {
        let mut starred = StarPromptState {
            status: StarPromptStatus::Pending,
            first_seen_secs: T0,
            launch_count: MIN_LAUNCHES,
            ..Default::default()
        };
        mark_starred(&mut starred);
        assert!(!should_show(&starred, T0 + 30 * DAY));
        assert!(!record_launch(&mut starred, T0 + 31 * DAY));
        assert_eq!(starred.launch_count, MIN_LAUNCHES);

        let mut dismissed = StarPromptState {
            status: StarPromptStatus::Pending,
            first_seen_secs: T0,
            launch_count: MIN_LAUNCHES,
            ..Default::default()
        };
        mark_dismissed(&mut dismissed);
        assert!(!should_show(&dismissed, T0 + 30 * DAY));
        assert!(!record_launch(&mut dismissed, T0 + 31 * DAY));
    }

    #[test]
    fn clock_skew_backwards_does_not_underflow() {
        let state = StarPromptState {
            status: StarPromptStatus::Pending,
            first_seen_secs: T0,
            launch_count: MIN_LAUNCHES,
            ..Default::default()
        };
        assert!(!should_show(&state, T0 - DAY));
    }

    #[test]
    fn app_settings_backwards_compatible_without_star_prompt_field() {
        let s: AppSettings = serde_json::from_str(r#"{"theme":"Dark"}"#).unwrap();
        assert_eq!(s.star_prompt, StarPromptState::default());
        assert_eq!(s.star_prompt.status, StarPromptStatus::Pending);
    }
}
