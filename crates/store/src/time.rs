//! Dates as the API writes them: `2026-12-22T10:00:00Z`.

use crate::types::Millis;

const DAY: i64 = 86_400;

/// Days since 1970 of a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // years that start in March end with the leap day
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year - 719_468
}

pub fn format(at: Millis) -> String {
    let seconds = at.div_euclid(1000);
    let (day, second) = (seconds.div_euclid(DAY), seconds.rem_euclid(DAY));
    // for any date since 1970, the right year or a few before
    let mut year = 1970 + day.div_euclid(366);
    while days(year + 1, 1, 1) <= day {
        year += 1;
    }
    let month = (1..=12).rev().find(|&month| days(year, month, 1) <= day).unwrap_or(1);
    let day = day - days(year, month, 1) + 1;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", second / 3600, second / 60 % 60, second % 60)
}

/// A date, then maybe a time, then maybe `Z` or a shift such as `+01:00`.
pub fn parse(text: &str) -> Option<Millis> {
    let number = |text: &str, range: std::ops::RangeInclusive<i64>| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok()).flatten().filter(|n| range.contains(n));
    let text = text.trim();
    let mut date = text.get(..10)?.split('-');
    let (year, month, day) = (number(date.next()?, 1..=9999)?, number(date.next()?, 1..=12)?, number(date.next()?, 1..=31)?);
    let mut seconds = days(year, month, day) * DAY;
    let time = text[10..].trim_start_matches(['T', ' ']);
    if !time.is_empty() {
        let end = time.find(['Z', '+', '-']).unwrap_or(time.len());
        let (clock, shift) = time.split_at(end);
        let mut clock = clock.trim().split('.').next()?.split(':');
        seconds += number(clock.next()?, 0..=23)? * 3600 + number(clock.next()?, 0..=59)? * 60 + clock.next().map_or(Some(0), |second| number(second, 0..=60))?;
        if !matches!(shift, "" | "Z") {
            let (hours, minutes) = shift[1..].split_at_checked(2)?;
            let ahead = number(hours, 0..=23)? * 3600 + number(minutes.trim_start_matches(':'), 0..=59).unwrap_or(0) * 60;
            seconds += if shift.starts_with('-') { ahead } else { -ahead };
        }
    }
    Some(seconds * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_come_back() {
        for (seconds, text) in [(0, "1970-01-01T00:00:00Z"), (951_782_400, "2000-02-29T00:00:00Z"), (1_798_671_599, "2026-12-30T22:59:59Z"), (4_107_542_400, "2100-03-01T00:00:00Z"), (-1, "1969-12-31T23:59:59Z")] {
            assert_eq!(format(seconds * 1000 + 999 * i64::from(seconds >= 0)), text);
            assert_eq!(parse(text), Some(seconds * 1000));
        }
        // every day of 400 years: the calendar repeats after that
        for day in 0..146_097 {
            assert_eq!(parse(&format(day * DAY * 1000)), Some(day * DAY * 1000));
        }
        assert_eq!(parse("2026-12-22"), parse("2026-12-22T00:00:00Z"));
        assert_eq!(parse("2026-12-22T10:00:00.123+01:30"), parse("2026-12-22 08:30:00"));
        for wrong in ["", "yesterday", "2026-13-01", "2026-12-22Tnoon", "2026-12-2é"] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }
}
