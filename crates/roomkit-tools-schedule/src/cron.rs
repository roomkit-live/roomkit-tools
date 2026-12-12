//! Numeric five-field cron. Match civil times first, then resolve the
//! selected minute in its zone. Elapsed intervals never use this path.

use std::collections::BTreeSet;

use jiff::{
    Timestamp,
    civil::Date,
    tz::{AmbiguousOffset, TimeZone},
};
use roomkit_tools_core::ToolError;

use super::invalid;

type Field = BTreeSet<i8>;

fn number(text: &str, min: i8, max: i8) -> Option<i8> {
    if !text.bytes().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (min..=max).contains(n))
}

fn field(text: &str, min: i8, max: i8) -> Result<Field, ToolError> {
    let error = || invalid("Invalid cron field. Use numbers in range, *, lists, ranges or steps.");
    let mut values = Field::new();
    for item in text.split(',') {
        let (base, step) = match item.split_once('/') {
            Some((base, step)) => (base, number(step, 1, max - min + 1).ok_or_else(error)?),
            None => (item, 1),
        };
        let (start, end) = if base == "*" {
            (min, max)
        } else if let Some((a, b)) = base.split_once('-') {
            let start = number(a, min, max).ok_or_else(error)?;
            (start, number(b, start, max).ok_or_else(error)?)
        } else {
            let start = number(base, min, max).ok_or_else(error)?;
            (start, if item.contains('/') { max } else { start })
        };
        values.extend((start..=end).step_by(usize::from(step.unsigned_abs())));
    }
    Ok(values)
}

#[derive(Clone, Debug)]
pub(super) struct Cron {
    minutes: Field,
    hours: Field,
    days: Field,
    months: Field,
    weekdays: Field,
    either_day: bool,
    zone: TimeZone,
}

impl Cron {
    pub(super) fn parse(expression: &str, zone: &str) -> Result<Self, ToolError> {
        if expression.len() > 256 || zone.len() > 128 {
            return Err(invalid("Cron expression or time zone too long."));
        }
        let parts: Vec<_> = expression.split_ascii_whitespace().collect();
        let [minute, hour, day, month, weekday] = parts.as_slice() else {
            return Err(invalid("Expected minute, hour, day, month and weekday."));
        };
        let mut weekdays = field(weekday, 0, 7)?;
        if weekdays.remove(&7) {
            weekdays.insert(0);
        }
        let rule = Self {
            minutes: field(minute, 0, 59)?,
            hours: field(hour, 0, 23)?,
            days: field(day, 1, 31)?,
            months: field(month, 1, 12)?,
            weekdays,
            either_day: !day.starts_with('*') && !weekday.starts_with('*'),
            zone: TimeZone::get(zone).map_err(|_| invalid("Unknown IANA time zone."))?,
        };
        // A leap year contains every possible month/day combination.
        if !rule.either_day
            && !rule
                .months
                .iter()
                .any(|&m| rule.days.iter().any(|&d| Date::new(2000, m, d).is_ok()))
        {
            return Err(invalid("The cron date never occurs."));
        }
        Ok(rule)
    }

    fn matches(&self, date: Date) -> bool {
        let day = self.days.contains(&date.day());
        let weekday = self
            .weekdays
            .contains(&date.weekday().to_sunday_zero_offset());
        self.months.contains(&date.month())
            && if self.either_day {
                day || weekday
            } else {
                day && weekday
            }
    }

    pub(super) fn next(&self, after: Timestamp) -> Option<Timestamp> {
        let start = self.zone.to_datetime(after);
        let mut date = start.date();
        // Bound even a rule whose every matching time falls in a zone gap.
        // The Gregorian calendar repeats after 400 years.
        for _ in 0..=146_097 {
            if self.matches(date) {
                let first_hour = if date == start.date() {
                    start.hour()
                } else {
                    0
                };
                for &hour in self.hours.range(first_hour..) {
                    let first_minute = if date == start.date() && hour == start.hour() {
                        start.minute() + 1
                    } else {
                        0
                    };
                    for &minute in self.minutes.range(first_minute..) {
                        let local = date.at(hour, minute, 0, 0);
                        let candidate = self.zone.to_ambiguous_timestamp(local);
                        if matches!(candidate.offset(), AmbiguousOffset::Gap { .. }) {
                            continue;
                        }
                        // A repeated minute belongs only to its first occurrence.
                        if let Ok(at) = candidate.earlier()
                            && at > after
                        {
                            return Some(at);
                        }
                    }
                }
            }
            date = date.tomorrow().ok()?;
        }
        None
    }
}
