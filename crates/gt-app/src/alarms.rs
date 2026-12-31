use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, Timelike};
use gt_core::{ActiveAlarmState, WakeAlarm};

const FADE_START_VOLUME: f32 = 0.04;

#[derive(Debug, Clone)]
struct ActiveFade {
    alarm: WakeAlarm,
    started_at: Instant,
    duration: Duration,
    target_volume: f32,
}

/// Evaluates persistent Wake-Up Alarms against local wall-clock time, handles Snooze timers,
/// and drives smooth quadratic volume fade-in ramps (works even while minimized to System Tray).
#[derive(Debug, Default)]
pub(crate) struct AlarmScheduler {
    pub alarms: Vec<WakeAlarm>,
    fired_slots: HashMap<i64, (i32, u32, u8, u8)>,
    active_fade: Option<ActiveFade>,
    snoozed: Option<(Instant, String, WakeAlarm)>,
}

impl AlarmScheduler {
    pub fn set_alarms(&mut self, alarms: Vec<WakeAlarm>) {
        self.alarms = alarms;
    }

    /// Evaluates alarms against `now_local` and returns `(triggered_alarms, oneshot_ids_to_disable)`.
    pub fn poll_due(&mut self, now_local: DateTime<Local>) -> (Vec<WakeAlarm>, Vec<i64>) {
        let mut triggered = Vec::new();
        let mut oneshots = Vec::new();

        // Check if a snoozed alarm is ready to re-fire.
        if let Some((deadline, _, _)) = &self.snoozed
            && Instant::now() >= *deadline
            && let Some((_, _, alarm)) = self.snoozed.take()
        {
            triggered.push(alarm);
        }

        let year = now_local.year();
        let ordinal = now_local.ordinal();
        let hour = now_local.hour() as u8;
        let minute = now_local.minute() as u8;
        let weekday_mon0 = now_local.weekday().num_days_from_monday() as u8;
        let slot = (year, ordinal, hour, minute);

        for alarm in &mut self.alarms {
            if !alarm.matches_local_time(hour, minute, weekday_mon0) {
                continue;
            }
            if self.fired_slots.get(&alarm.id) == Some(&slot) {
                continue;
            }
            self.fired_slots.insert(alarm.id, slot);
            if alarm.days_mask == 0 {
                alarm.enabled = false;
                oneshots.push(alarm.id);
            }
            triggered.push(alarm.clone());
        }

        (triggered, oneshots)
    }

    /// Starts a smooth volume fade-in ramp for `alarm` and returns the initial UI banner state.
    pub fn start_fade(&mut self, alarm: WakeAlarm) -> ActiveAlarmState {
        self.snoozed = None;
        let dur = Duration::from_secs(u64::from(alarm.fade_in_secs.clamp(5, 300)));
        let target = alarm.target_volume.clamp(0.10, 1.0);
        let state = ActiveAlarmState {
            alarm_id: alarm.id,
            label: alarm.label.clone(),
            source_title: if alarm.source_title.is_empty() {
                alarm.source_kind.label().to_string()
            } else {
                alarm.source_title.clone()
            },
            fade_progress: 0.0,
            snoozed_until_label: None,
        };
        self.active_fade = Some(ActiveFade {
            alarm,
            started_at: Instant::now(),
            duration: dur,
            target_volume: target,
        });
        state
    }

    /// Computes the next volume step for an active fade-in ramp.
    /// Returns `Some((volume, ui_state, finished))` while fading.
    pub fn tick_fade(&mut self) -> Option<(f32, ActiveAlarmState, bool)> {
        let fade = self.active_fade.as_ref()?;
        let elapsed = fade.started_at.elapsed().as_secs_f32();
        let total = fade.duration.as_secs_f32().max(1.0);
        let linear = (elapsed / total).clamp(0.0, 1.0);
        // Gentle quadratic ease-in feels natural for waking up without jarring jumps.
        let eased = linear * linear;
        let volume =
            (FADE_START_VOLUME + (fade.target_volume - FADE_START_VOLUME) * eased).clamp(0.0, 1.0);
        let finished = linear >= 1.0;

        let state = ActiveAlarmState {
            alarm_id: fade.alarm.id,
            label: fade.alarm.label.clone(),
            source_title: if fade.alarm.source_title.is_empty() {
                fade.alarm.source_kind.label().to_string()
            } else {
                fade.alarm.source_title.clone()
            },
            fade_progress: linear,
            snoozed_until_label: None,
        };
        if finished {
            // Keep the banner visible at 100% until dismissed or snoozed, but stop updating volume.
        }
        Some((volume, state, finished))
    }

    /// Snoozes the currently active alarm for `minutes` minutes.
    pub fn snooze(&mut self, minutes: u16) -> Option<ActiveAlarmState> {
        let mins = minutes.clamp(1, 60);
        let alarm = self
            .active_fade
            .take()
            .map(|f| f.alarm)
            .or_else(|| self.snoozed.take().map(|(_, _, a)| a))?;
        let until_local = Local::now() + chrono::Duration::minutes(i64::from(mins));
        let until_label = format!("{:02}:{:02}", until_local.hour(), until_local.minute());
        let state = ActiveAlarmState {
            alarm_id: alarm.id,
            label: alarm.label.clone(),
            source_title: alarm.source_title.clone(),
            fade_progress: 0.0,
            snoozed_until_label: Some(until_label.clone()),
        };
        self.snoozed = Some((
            Instant::now() + Duration::from_secs(u64::from(mins) * 60),
            until_label,
            alarm,
        ));
        Some(state)
    }

    /// Dismisses any active or snoozed alarm state.
    pub fn dismiss(&mut self) {
        self.active_fade = None;
        self.snoozed = None;
    }

    pub fn is_fading(&self) -> bool {
        self.active_fade.is_some()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn triggers_due_alarm_once_per_minute_and_disables_oneshot() {
        let mut sched = AlarmScheduler::default();
        sched.set_alarms(vec![WakeAlarm {
            id: 7,
            label: "One-Shot Alarm".into(),
            enabled: true,
            hour: 7,
            minute: 30,
            days_mask: 0, // one-shot
            ..Default::default()
        }]);

        let ts = Local
            .with_ymd_and_hms(2026, 12, 31, 7, 30, 5)
            .single()
            .expect("local datetime");
        let (due1, oneshots1) = sched.poll_due(ts);
        assert_eq!(due1.len(), 1);
        assert_eq!(oneshots1, vec![7]);

        // Polling again in the same minute must NOT double-trigger!
        let (due2, oneshots2) = sched.poll_due(ts);
        assert!(due2.is_empty());
        assert!(oneshots2.is_empty());
    }

    #[test]
    fn fade_ramp_starts_soft_and_snooze_schedules_retrigger() {
        let mut sched = AlarmScheduler::default();
        let alarm = WakeAlarm {
            id: 3,
            label: "Morning Jazz".into(),
            fade_in_secs: 30,
            target_volume: 0.85,
            ..Default::default()
        };
        let state = sched.start_fade(alarm);
        assert_eq!(state.alarm_id, 3);
        let (vol, st, done) = sched.tick_fade().expect("active fade");
        assert!((FADE_START_VOLUME..=0.15).contains(&vol));
        assert!(!done);
        assert!(st.fade_progress < 0.2);

        let snoozed = sched.snooze(9).expect("snooze state");
        assert!(snoozed.snoozed_until_label.is_some());
        assert!(!sched.is_fading());
    }
}
