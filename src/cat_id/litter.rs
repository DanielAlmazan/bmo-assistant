//! Litter-box log: visits per cat on the camera marked as the litter box.
//!
//! Every pet event on that camera is a visit ([`EventType::Pet`]: what the
//! cat detector saw, plus the motion events the identifier or the owner
//! named); who it was comes from its tags ([`Event::pets`]) and how long
//! from `ended_at`. Events that turned out not to be a cat don't count. [`daily`] makes the
//! per-day table the web and Telegram show, and [`habit_changes`] spots a
//! cat that suddenly goes far more often, or stops going, compared with its
//! previous week: one of the first signs of urinary trouble in cats.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde::Serialize;

use super::archive::{Event, EventType};

/// Days of history behind the usual rate.
pub const BASELINE_DAYS: i64 = 7;
/// Days of log a cat needs before its habits are judged.
pub const MIN_HISTORY_DAYS: i64 = 5;

/// One visit to the litter box.
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    /// When the cat arrived.
    pub at: DateTime<Utc>,
    /// How long it stayed, once it left.
    pub minutes: Option<f32>,
    /// Who it was; `None` when nobody knows yet.
    pub cats: Option<Vec<String>>,
}

/// The visits among `sightings` (any camera filtering is the caller's).
pub fn visits(sightings: &[Event]) -> Vec<Visit> {
    sightings
        .iter()
        .filter(|sighting| sighting.kind == EventType::Pet)
        .map(|sighting| {
            let pets = sighting.pets();
            let minutes = sighting
                .ended_at
                .map(|end| ((end - sighting.started_at).num_seconds().max(0) as f32) / 60.0);
            Visit {
                at: sighting.started_at,
                minutes,
                cats: (!pets.is_empty()).then_some(pets),
            }
        })
        .collect()
}

/// One cat's day.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CatDay {
    /// Visits.
    pub visits: u32,
    /// Minutes inside, over the visits that ended.
    pub minutes: f32,
}

/// One day of the log (local time).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Day {
    /// The day, local time.
    pub date: NaiveDate,
    /// Known cats' visits.
    pub cats: BTreeMap<String, CatDay>,
    /// Visits of a cat nobody identified.
    pub unknown: u32,
}

/// The last `days` days ending `today`, newest first.
pub fn daily(visits: &[Visit], days: u32, today: NaiveDate) -> Vec<Day> {
    let mut table: Vec<Day> = (0..days)
        .map(|back| Day {
            date: today - Duration::days(i64::from(back)),
            cats: BTreeMap::new(),
            unknown: 0,
        })
        .collect();
    for visit in visits {
        let date = visit.at.with_timezone(&Local).date_naive();
        let Some(day) = table.iter_mut().find(|day| day.date == date) else {
            continue;
        };
        match &visit.cats {
            Some(cats) => {
                for cat in cats {
                    let entry = day.cats.entry(cat.clone()).or_default();
                    entry.visits += 1;
                    entry.minutes += visit.minutes.unwrap_or(0.0);
                }
            }
            None => day.unknown += 1,
        }
    }
    table
}

/// A change worth telling the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HabitChange {
    /// The cat.
    pub cat: String,
    /// `true`: far more visits; `false`: none at all.
    pub more: bool,
    /// The message.
    pub message: String,
}

/// Cats whose last 24 h differ sharply from their previous week: at least
/// double (and 3 more) visits than usual, or none when they usually go at
/// least once a day. Needs [`MIN_HISTORY_DAYS`] of log; «none» is not
/// claimed while over a third of the last day's visits are unidentified.
pub fn habit_changes(visits: &[Visit], names: &[String], now: DateTime<Utc>) -> Vec<HabitChange> {
    let Some(first) = visits.iter().map(|visit| visit.at).min() else {
        return Vec::new();
    };
    if now - first < Duration::days(MIN_HISTORY_DAYS) {
        return Vec::new();
    }
    let day_ago = now - Duration::days(1);
    let baseline_from = day_ago - Duration::days(BASELINE_DAYS);
    let baseline_days =
        ((day_ago - first.max(baseline_from)).num_minutes() as f32 / 1440.0).max(1.0);
    let recent: Vec<&Visit> = visits
        .iter()
        .filter(|v| v.at > day_ago && v.at <= now)
        .collect();
    let unknown_recent = recent.iter().filter(|v| v.cats.is_none()).count();
    let mostly_known = unknown_recent * 3 <= recent.len();
    let count = |cat: &str, visits: &mut dyn Iterator<Item = &Visit>| {
        visits
            .filter(|v| {
                v.cats
                    .as_ref()
                    .is_some_and(|cats| cats.iter().any(|c| c == cat))
            })
            .count() as f32
    };
    let mut changes = Vec::new();
    for cat in names {
        let last_day = count(cat, &mut recent.iter().copied());
        let usual = count(
            cat,
            &mut visits
                .iter()
                .filter(|v| v.at > baseline_from && v.at <= day_ago),
        ) / baseline_days;
        if usual >= 1.0 && last_day == 0.0 && mostly_known {
            changes.push(HabitChange {
                cat: cat.clone(),
                more: false,
                message: format!(
                    "🐾 {cat} no ha ido al arenero en las últimas 24 horas (suele ir {} al día). Si sigue así, conviene vigilarlo.",
                    times(usual)
                ),
            });
        } else if usual > 0.0 && last_day >= (usual * 2.0).max(usual + 3.0) {
            changes.push(HabitChange {
                cat: cat.clone(),
                more: true,
                message: format!(
                    "🐾 {cat} ha ido al arenero {} veces en las últimas 24 horas, cuando suele ir {} al día. Ir mucho más de lo normal puede ser señal de un problema urinario.",
                    last_day as u32,
                    times(usual)
                ),
            });
        }
    }
    changes
}

/// One decimal, Spanish comma, no «,0».
fn decimal(value: f32) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").unwrap_or(&text).replace('.', ",")
}

fn times(rate: f32) -> String {
    let text = decimal(rate);
    if text == "1" {
        "una vez".to_string()
    } else {
        format!("{text} veces")
    }
}

/// Telegram summary: today and the daily average of the last week per cat.
pub fn summary(days: &[Day], names: &[String], camera: &str) -> String {
    let mut text = format!("🐾 Arenero («{camera}»)\n");
    let today = days.first();
    let week: Vec<&Day> = days.iter().skip(1).take(BASELINE_DAYS as usize).collect();
    for cat in names {
        let today_visits = today
            .and_then(|day| day.cats.get(cat))
            .map_or(0, |c| c.visits);
        let week_visits: u32 = week
            .iter()
            .filter_map(|day| day.cats.get(cat))
            .map(|c| c.visits)
            .sum();
        let average = if week.is_empty() {
            0.0
        } else {
            week_visits as f32 / week.len() as f32
        };
        text.push_str(&format!(
            "• {cat}: {today_visits} hoy · {} de media los 7 días anteriores\n",
            decimal(average)
        ));
    }
    let unknown = today.map_or(0, |day| day.unknown);
    if unknown > 0 {
        text.push_str(&format!(
            "• Sin identificar hoy: {unknown} (revísalas en Cámaras › Eventos para que cuenten)\n"
        ));
    }
    text.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(hours_ago: i64, cat: Option<&str>, now: DateTime<Utc>) -> Visit {
        Visit {
            at: now - Duration::hours(hours_ago),
            minutes: Some(2.0),
            cats: cat.map(|c| vec![c.to_string()]),
        }
    }

    fn week(now: DateTime<Utc>, cat: &str, per_day: i64) -> Vec<Visit> {
        (1..=8)
            .flat_map(|day| (0..per_day).map(move |i| (day, i)))
            .map(|(day, i)| visit(day * 24 + 2 + i, Some(cat), now))
            .collect()
    }

    fn names() -> Vec<String> {
        vec!["Luna".into(), "Nube".into()]
    }

    #[test]
    fn normal_days_raise_nothing() {
        let now = Utc::now();
        let mut log = week(now, "Luna", 3);
        log.extend([
            visit(1, Some("Luna"), now),
            visit(5, Some("Luna"), now),
            visit(9, Some("Luna"), now),
        ]);
        assert!(habit_changes(&log, &names(), now).is_empty());
    }

    #[test]
    fn far_more_visits_are_reported() {
        let now = Utc::now();
        let mut log = week(now, "Luna", 2);
        log.extend((0..7).map(|h| visit(h * 3, Some("Luna"), now)));
        let changes = habit_changes(&log, &names(), now);
        assert_eq!(changes.len(), 1);
        assert!(
            changes[0].more && changes[0].message.contains("7 veces"),
            "{}",
            changes[0].message
        );
    }

    #[test]
    fn no_visits_are_reported_unless_many_are_unknown() {
        let now = Utc::now();
        let log = week(now, "Luna", 3);
        let changes = habit_changes(&log, &names(), now);
        assert_eq!(changes.len(), 1);
        assert!(
            !changes[0].more && changes[0].message.contains("suele ir 3 veces"),
            "{}",
            changes[0].message
        );
        let mut unsure = log.clone();
        unsure.extend([visit(2, None, now), visit(4, None, now)]);
        assert!(habit_changes(&unsure, &names(), now).is_empty());
    }

    #[test]
    fn too_little_history_says_nothing() {
        let now = Utc::now();
        let log: Vec<Visit> = (0..10).map(|h| visit(h, Some("Luna"), now)).collect();
        assert!(habit_changes(&log, &names(), now).is_empty());
    }

    #[test]
    fn daily_table_and_summary() {
        let now = Utc::now();
        let today = now.with_timezone(&Local).date_naive();
        let log = vec![
            Visit {
                at: now,
                minutes: Some(3.0),
                cats: Some(vec!["Luna".into()]),
            },
            Visit {
                at: now,
                minutes: None,
                cats: None,
            },
        ];
        let days = daily(&log, 8, today);
        assert_eq!(days.len(), 8);
        assert_eq!(
            days[0].cats.get("Luna"),
            Some(&CatDay {
                visits: 1,
                minutes: 3.0
            })
        );
        assert_eq!(days[0].unknown, 1);
        let text = summary(&days, &names(), "Arenero");
        assert!(text.contains("• Luna: 1 hoy · 0 de media"), "{text}");
        assert!(text.contains("Sin identificar hoy: 1"), "{text}");
        assert_eq!(times(1.0), "una vez");
        assert_eq!(times(2.5), "2,5 veces");
    }
}
